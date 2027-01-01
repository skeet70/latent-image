#![no_std]

//! The 16-byte trace record and its kind byte. The Haskell mirror of the record layout is
//! `Replacement.Trace.Layout`; the startup journal's container, ring layout and site block live here.

pub const RECORD_BYTES: u32 = 16;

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
    /// Retained code entering an owned entry: (source task << 16 | request code, request header).
    OwnedEnter = 16,
    /// That entry returning: (source task << 16 | request code, residue).
    OwnedReturn = 17,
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
            16 => Kind::OwnedEnter,
            17 => Kind::OwnedReturn,
            _ => return None,
        })
    }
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

/// The startup journal's `BOOTJ003` container: the J001 sample, a ring header, the ring, its
/// summary, Task 28's stack field and the startup-state block. The Haskell reader is
/// `recovery/StartupJournal.hs`.
pub mod journal {
    /// The header tag through byte 15.
    pub const TAG: [u8; 16] = *b"XM1JNL01BOOTJ003";
    /// Bytes 16..168 hold the J001 sample fields.
    pub const SAMPLE_END: u32 = 168;
    /// The shared recorder's digest: five words per core, then the JPEG pending word, its magic and the summary overflows.
    pub const TRACE_OFFSET: u32 = SAMPLE_END;
    pub const TRACE_WORDS: u32 = 14;
    pub const TRACE_BYTES: u32 = TRACE_WORDS * 4;
    /// Record size, capacity, stored, dropped, foreign, clock source, rate, modulus.
    pub const RING_HEADER_BYTES: u32 = 32;
    pub const RECORDS_OFFSET: u32 = TRACE_OFFSET + TRACE_BYTES + RING_HEADER_BYTES;
    /// Keep-first; records past `CAPACITY` continue in the wrapping ring.
    pub const CAPACITY: u32 = 52;
    pub const RECORDS_BYTES: u32 = CAPACITY * super::RECORD_BYTES;
    /// Record size, capacity, first stored sequence, written.
    pub const WRAP_HEADER_BYTES: u32 = 16;
    pub const WRAP_OFFSET: u32 = RECORDS_OFFSET + RECORDS_BYTES;
    /// The latest records, overwritten oldest first; `written` counts every record past `CAPACITY`.
    /// The card holds sequences `first..written` in order from the first record, not ring positions.
    pub const WRAP_CAPACITY: u32 = 7;
    pub const WRAP_BYTES: u32 = WRAP_CAPACITY * super::RECORD_BYTES;
    /// Summary: used request rows, used retained rows, then the rows.
    pub const SUMMARY_OFFSET: u32 = WRAP_OFFSET + WRAP_HEADER_BYTES + WRAP_BYTES;
    pub const REQUEST_ROWS: u32 = 24;
    pub const RETAINED_ROWS: u32 = 64;
    pub const REQUEST_ROW_BYTES: u32 = 16;
    pub const RETAINED_ROW_BYTES: u32 = 12;
    pub const SUMMARY_BYTES: u32 = 8 + REQUEST_ROWS * REQUEST_ROW_BYTES + RETAINED_ROWS * RETAINED_ROW_BYTES;
    /// Task 28's stack: base, size, fill word, and the bytes from the base still holding the fill.
    pub const STACK_OFFSET: u32 = SUMMARY_OFFSET + SUMMARY_BYTES;
    pub const STACK_FIELD_BYTES: u32 = 16;
    pub const STATE_OFFSET: u32 = STACK_OFFSET + STACK_FIELD_BYTES;
    pub const SLOT_BYTES: u32 = 4096;
    /// The slot's CRC32 of every byte before it.
    pub const CRC_OFFSET: u32 = SLOT_BYTES - 4;

    /// The copy in the card area: the same record without the summary's last `GAP_BYTES`, which only more rows than any
    /// recorded run had would reach, with its own tag and CRC.
    pub mod area {
        pub const TAG: [u8; 16] = *b"XM1JNL01BOOTJ004";
        pub const RECORD_BYTES: u32 = 4032;
        pub const CRC_OFFSET: u32 = RECORD_BYTES - 4;
        pub const GAP_BYTES: u32 = super::SLOT_BYTES - RECORD_BYTES;
        pub const GAP_OFFSET: u32 = super::STACK_OFFSET - GAP_BYTES;
    }

    /// The startup-state block, read-only samples taken as each generation is encoded, from `STATE_OFFSET` to the
    /// CRC. Offsets are from `STATE_OFFSET`; every field is a little-endian word.
    pub mod state {
        /// `STB1` blocks hold each counter page's words at fixed offsets; `STB2` blocks hold them in `ROWS`.
        pub const MAGIC: u32 = u32::from_le_bytes(*b"STB2");
        pub const TICK: u32 = 0x004;
        /// Task 59's channel halfwords 0x972e88..0x972e93, its completion mask 0x9570ac, the
        /// channel-three result 0x9570d8, the startup-mode word 0x9570dc, its last message type
        /// 0x957084 and its stage word 0x95709c.
        pub const GATE: u32 = 0x008;
        pub const GATE_ADDRESSES: [u32; 8] = [0x972e88, 0x972e8c, 0x972e90, 0x9570ac, 0x9570d8, 0x9570dc, 0x957084, 0x95709c];
        /// One row per id: id, domain << 16 | slot (0 when no slot holds the id; bit 31 when the
        /// definition's stack leaves DRAM and was not scanned), state | priority << 8 | flags << 16,
        /// stack base, stack bytes, bytes from the base still holding the id fill.
        pub const TASKS: u32 = 0x028;
        pub const TASK_IDS: [u32; 7] = [1, 2, 7, 28, 34, 59, 73];
        pub const TASK_ROW_BYTES: u32 = 24;
        /// A definition's stack must lie below this physical address to be scanned.
        pub const DRAM_END: u32 = 0x0200_0000;
        /// Arena base, arena end, highest nonzero word below the pool's end sentinel (0 for none).
        pub const HEAP: u32 = 0x0d0;
        pub const HEAP_ARENA: (u32, u32) = (0xa71a00, 0xaca400);
        /// Words of Task 34's actor block 0x96bd58 at these offsets.
        pub const PANEL_ACTOR: u32 = 0x0dc;
        pub const PANEL_ACTOR_BASE: u32 = 0x96bd58;
        pub const PANEL_ACTOR_OFFSETS: [u32; 7] = [0x14, 0x18, 0x1c, 0x28, 0x48, 0x1cc, 0x1d0];
        /// Panel state words 0x96bd74..=0x96bd9c.
        pub const PANEL_STATE: u32 = 0x0f8;
        pub const PANEL_STATE_RANGE: (u32, u32) = (0x96bd74, 0x96bda0);
        /// Each engine's scanout runtime 0x9553cc + 0x58 * engine at these offsets.
        pub const SCANOUT_RUNTIME: u32 = 0x124;
        pub const SCANOUT_RUNTIME_OFFSETS: [u32; 6] = [0, 4, 8, 0x0c, 0x14, 0x54];
        /// Timing state 0x9429f4 at +0x10, +0x14, +0x1c, +0x20, then the selector 0x942a4c.
        pub const TIMING: u32 = 0x154;
        pub const TIMING_ADDRESSES: [u32; 5] = [0x942a04, 0x942a08, 0x942a10, 0x942a14, 0x942a4c];
        /// Scheduler cells 0x917ed0..=0x917ee0.
        pub const IRQ_CELLS: u32 = 0x168;
        pub const IRQ_CELLS_RANGE: (u32, u32) = (0x917ed0, 0x917ee4);
        pub const OPTIONS: u32 = 0x17c;
        pub const OPTIONS_ADDRESS: u32 = 0x916610;
        /// Engine one's scanout control, which stock `display_reset_register_bank` 0x6c9160 reads on
        /// Task 73 during the first capture. Read only when the witness byte, engine one's capture count
        /// (runtime +0x54) in this block's `SCANOUT_RUNTIME` sample, is nonzero; 0 and not sampled otherwise.
        pub const SCANOUT_CONTROL: u32 = 0x180;
        pub const SCANOUT_CONTROL_ADDRESS: u32 = 0xfff6e000;
        pub const SCANOUT_CONTROL_WITNESS: u32 = SCANOUT_RUNTIME + 4 * (SCANOUT_RUNTIME_OFFSETS.len() as u32 + 5);
        const _: () = assert!(SCANOUT_RUNTIME_OFFSETS[5] == 0x54);
        /// The FIFO guard's slow-path count per core: owned `XM1_TRACE` counter 384 + 51 at 0xad9000.
        pub const GUARD_COUNTS: u32 = 0x184;
        pub const GUARD_COUNT_ADDRESSES: [u32; 2] = [0xadc00c, 0xadf00c];
        /// Copies of `display_progress` [0, 0xe0), [0x100, 0x13c), [0x180, 0x1a0), [0x1c0, 0x1e0).
        pub const PROGRESS: u32 = 0x18c;
        pub const PROGRESS_RANGES: [(u32, u32); 4] = [(0x000, 0x0e0), (0x100, 0x13c), (0x180, 0x1a0), (0x1c0, 0x1e0)];
        pub const ENGINE_SELECTION: u32 = 0x2e8;
        pub const ENGINE_SELECTION_ADDRESSES: [u32; 2] = [0x955b08, 0x955b20];
        /// Stack readings, taken with interrupts masked: the encoding core; the lowest word of
        /// `IRQ_PAINTED` not holding `PAINT` since that core's first generation painted it
        /// (`IRQ_PAINTED.1` when none); the tick of that paint (0 before it); the lowest nonzero word
        /// of `FIQ_SYS_SCANNED` (0 for none).
        pub const STACKS: u32 = 0x2f0;
        pub const PAINT: u32 = u32::from_le_bytes(*b"IRQP");
        pub const IRQ_PAINTED: (u32, u32) = (0x7000_1000, 0x7000_1ffc);
        pub const FIQ_SYS_SCANNED: (u32, u32) = (0x7000_0c00, 0x7000_1000);
        /// From KD5a on the interrupt stack takes in the FIQ, SYS, abort and undefined stacks. The loader paints it before
        /// the first interrupt. The third word is then `PAINTED_AT_START`, the fourth the lowest word of
        /// `STARTED_FAULT_PAINTED` not holding `PAINT` (`STARTED_FAULT_PAINTED.1` when none).
        pub const STARTED_IRQ_PAINTED: (u32, u32) = (STARTED_FAULT_PAINTED.1, 0x7000_1ffc);
        /// The boot record's stack until the loader's entry leaves it. Abort mode's stack then ends at its end,
        /// undefined mode's at its middle.
        pub const STARTED_FAULT_PAINTED: (u32, u32) = (0x7000_0000, 0x7000_0800);
        pub const PAINTED_AT_START: u32 = u32::MAX;
        /// Words of the render unit's `rb_render_frame_record` at `RENDER_FRAME_RECORD`: the low words of the last
        /// and acknowledged sequences, owned frames, wait failures, drain.
        pub const FRAME_RECORD: u32 = 0x300;
        pub const RENDER_FRAME_RECORD: u32 = 0xb1_0000;
        pub const FRAME_RECORD_OFFSETS: [u32; 5] = [0x10, 0x18, 0x3c, 0x40, 0x38];
        /// A copy of `display_progress` [`TIMER`, `TIMER` + 2 * `TIMER_ROW_BYTES`).
        pub const TIMER_PROGRESS: u32 = 0x314;
        /// Per domain, A then B, through the configuration's timer words (+0x20..+0x2c): tick, base, count,
        /// node 1's expiry and entry, that entry's callback word, then the highest node of the first
        /// `TIMER_SCANNED_NODES` whose entry word is nonzero (0 for none). Node words are 0 for an empty heap
        /// and every word read through a pointer outside DRAM is 0.
        pub const TIMER_KERNEL: u32 = 0x334;
        pub const TIMER_KERNEL_WORDS: u32 = 7;
        pub const TIMER_CONFIGURATIONS: [u32; 2] = [0x4005_46d4, 0x400e_4694];
        pub const TIMER_SCANNED_NODES: u32 = 184;
        /// The image-4 task-pool cursor.
        pub const TASK_POOL_CURSOR: u32 = 0x36c;
        pub const TASK_POOL_CURSOR_ADDRESS: u32 = 0x89_ea98;
        /// Domain A's runtime record of each gate channel (`GATE_CHANNELS`), A `0x4005a00c + 32 * (n - 1)`, with its
        /// `queue_progress` channel word: buffered count | write index << 8 | high water << 16 | drops << 24, each
        /// a byte (drops saturating). 0 when the page magic is absent.
        pub const GATE_CHANNEL_SAMPLES: u32 = 0x370;
        pub const GATE_CHANNELS: [u32; 2] = [0x3b, 0x22];
        pub const DATA_QUEUE_CONTROLS_A: u32 = 0x4005_a00c;
        /// `dispatch_runtime.last_error`, image 4 `0x40a0f3d0 + 0x45c`.
        pub const LAST_ERROR: u32 = 0x378;
        pub const LAST_ERROR_ADDRESS: u32 = 0x40a0_f82c;
        /// One row per `NAMED_SEMAPHORES` entry, domain A: count, maximum, the first waiting task (0 when the queue
        /// is empty), and its `semaphore_progress` row word (0 when the page magic is absent).
        pub const SEMAPHORE_NAMED: u32 = 0x37c;
        /// Semaphore 53 is the VGLIB lock (Task 73); 22 is Task 34's SPI-bus lock, the semaphore Task 34 last
        /// waited on in K3's first PLAY journal.
        pub const NAMED_SEMAPHORES: [u32; 2] = [53, 22];
        pub const SEMAPHORE_CONFIGS_A: u32 = 0x4005_dfd8;
        pub const SEMAPHORE_CONTROLS_A: u32 = 0x4005_af0c;
        /// One row per `GATE_TASK_IDS` entry, found as `TASKS` finds its id: T+0x0c with bits 24..32 replaced by the
        /// task's `semaphore_progress::LAST_WAITED` byte (0 when the page magic is absent), T+0x14 (the wait record),
        /// and that record's words +0x04 (the object queue it waits on) and +0x00 (armed timer entry or result).
        /// A row is 0 when no slot holds the id, and record words are 0 when T+0x14 leaves DRAM.
        pub const GATE_TASK_WAITS: u32 = 0x39c;
        pub const GATE_TASK_IDS: [u32; 5] = [1, 28, 34, 59, 73];
        /// The words at `CRITICAL_ADDRESSES`: the global lock word, image 4's nested-critical count
        /// (`dispatch_native_state` 0x40a0f3d0 + 0x454), the A and B handler-context words and A's dispatch-enabled
        /// word.
        pub const CRITICAL: u32 = 0x3ec;
        pub const CRITICAL_ADDRESSES: [u32; 5] = [0x400c_0804, 0x40a0_f824, 0x4005_45a4, 0x400e_4564, 0x4005_4764];
        /// The `journal_rows` table rows the copier skipped.
        pub const ROWS_SKIPPED: u32 = 0x400;
        /// The table's rows, copied in table order. A skipped row's bytes stay 0.
        pub const ROWS: u32 = 0x404;
        pub const BYTES: u32 = super::CRC_OFFSET - super::STATE_OFFSET;
        const _: () = assert!(TIMER_PROGRESS + 2 * super::super::display_progress::TIMER_ROW_BYTES == TIMER_KERNEL);
        const _: () = assert!(TIMER_KERNEL + 2 * 4 * TIMER_KERNEL_WORDS == TASK_POOL_CURSOR);
        const _: () = assert!(TASK_POOL_CURSOR + 4 == GATE_CHANNEL_SAMPLES);
        const _: () = assert!(GATE_CHANNEL_SAMPLES + 4 * GATE_CHANNELS.len() as u32 == LAST_ERROR);
        const _: () = assert!(LAST_ERROR + 4 == SEMAPHORE_NAMED);
        const _: () = assert!(SEMAPHORE_NAMED + 16 * NAMED_SEMAPHORES.len() as u32 == GATE_TASK_WAITS);
        const _: () = assert!(GATE_TASK_WAITS + 16 * GATE_TASK_IDS.len() as u32 == CRITICAL);
        const _: () = assert!(GATE_TASK_IDS.len() as u32 == super::super::helper_progress::GATE_TASKS.len() as u32);
        const _: () = assert!(CRITICAL + 4 * CRITICAL_ADDRESSES.len() as u32 == ROWS_SKIPPED && ROWS_SKIPPED + 4 == ROWS);
        const _: () = assert!(ROWS < BYTES);
    }
    /// The BOOTJ003 file service's `XM1_JOURNAL_STARTUP_RECEIPT` (0xaee020) phase word, inside
    /// `STARTUP_WRITTEN_PHASES` once generation 2 was written.
    pub const STARTUP_RECEIPT_PHASE: u32 = 0xaee024;
    pub const STARTUP_WRITTEN_PHASES: (u32, u32) = (4, 13);
    /// Tick cell `0x400c0800` times reload 30000 plus the up-counting kernel timer `0xfff91000`.
    pub const CLOCK_SOURCE: u32 = u32::from_le_bytes(*b"TICK");
    pub const CLOCK_HZ: u32 = 2_996_400;
    /// 0 means 2^32.
    pub const CLOCK_MODULUS: u32 = 0;

    /// The journal's site block (`replacement/file_service/journal-sites.json`).
    pub mod site {
        pub const WORKER: u16 = 0x0a01;
        pub const VOLUME: u16 = 0x0a02;
        pub const CATALOG: u16 = 0x0a03;
        pub const SEARCH: u16 = 0x0a04;
        pub const STORAGE: u16 = 0x0a05;
        pub const HANDLE: u16 = 0x0a06;
        pub const REQUEST: u16 = 0x0a07;
        pub const JOURNAL: u16 = 0x0a08;
        pub const JOURNAL_FINAL: u16 = 0x0a09;
        pub const JOURNAL_PLAY: u16 = 0x0a0a;
    }
}

/// The persistence guard's refusals, in the last two words of the journal copier's bank window; 0 until one happens. The
/// guard's own per-entry counts (`XM1_C1_TRACE`) hold the requests.
pub mod guard_progress {
    pub const BASE: u32 = 0xb2_0bf8;
    pub const ALIAS: u32 = 0x4000_0000;
    /// The last refused call: its `ENTRIES` index plus 1 in bits 24..32, and below them its field, a backup write's key or
    /// the low bits of a NAND request's offset.
    pub const ENTRY: u32 = 0x00;
    /// The refusals, saturating at 255, in bits 24..32; the core that made the last in bit 23; its caller's return
    /// address over 4 below them.
    pub const LAST: u32 = 0x04;
    pub const BYTES: u32 = 8;
    /// Core 0's calls of the backup-register guard, refused or not; a healthy start-up makes
    /// `guard_refusal::BACKUP_REQUESTS_EXPECTED`.
    pub const BACKUP_REQUESTS: u32 = 0xad_c004;
    /// The start-up status `0x6a5aac` stores (`0x6a5b14`): the port's word masked with 0xf3.
    pub const START_STATUS: u32 = 0x89_f824;

    pub const fn entry(index: u32, field: u32) -> u32 {
        (index + 1) << 24 | field & 0xff_ffff
    }

    /// `LAST` after one more refusal.
    pub const fn last(before: u32, core: u32, caller: u32) -> u32 {
        let count = before >> 24;
        (count + (count != 0xff) as u32) << 24 | (core & 1) << 23 | caller >> 2 & 0x7f_ffff
    }
    const _: () = assert!(BASE + BYTES == super::scheduler_progress::BASE + super::scheduler_progress::BYTES);
    const _: () = assert!(BASE >= super::scheduler_progress::BASE + super::scheduler_progress::WINDOW_BYTES);
}

/// The startup journal's row table in the fixed bank, written by the stager (`recovery/JournalTable.hs`). From
/// `FIRST_ROW`, each row is the address the file service reads and a byte length; a row whose address is 0 ends the
/// table. The file service copies each row into `journal::state::ROWS` in order when the row is word-aligned and lies
/// inside one of `WINDOWS`, and counts it in `journal::state::ROWS_SKIPPED` otherwise.
pub mod journal_rows {
    pub const TABLE: u32 = 0xb2_0800;
    pub const FIRST_ROW: u32 = TABLE + 4;
    pub const TABLE_END: u32 = 0xb2_0a00;
    pub const ROW_BYTES: u32 = 8;
    pub const ALIAS: u32 = 0x4000_0000;
    /// Domain A's VFP owner word, written through the write-back cache on core 0 and read there.
    pub const VFP_OWNER_A: u32 = 0x0004_dad4;
    /// The exception-record class words of domains A and B, written through the uncached alias.
    pub const EXCEPTION_CLASS: [u32; 2] = [0x4004_f118, 0x400d_f0d8];
    /// `core1_regions`' settled record `[DONE, SAMPLED)`, written by core 1 through the uncached alias.
    pub const CORE1_SETTLED: u32 =
        ALIAS | (super::core1_regions::BASE + super::core1_regions::SETTLED + super::core1_regions::DONE);
    /// The counter pages of domain B's owned kernel families.
    pub const DOMAIN_B_PAGES: [u32; 2] = [ALIAS | 0xb2_4600, ALIAS | 0xb2_5000];
    /// Domain B's kernel cells: two lock words, the reschedule word, then running, dispatch enabled and selected.
    pub const B_KERNEL: [[u32; 2]; 3] = [[0x400e_4580, 0x400e_4588], [0x400e_4698, 0x400e_469c], [0x400e_4720, 0x400e_472c]];
    /// Through the uncached alias: the K2 to K4 counter pages and the run from K5's page to the end of K9's and the pages after it. Then the
    /// three single words, the core-1 settled record's head, the backup guard's request count, the start-up status and domain B's.
    pub const WINDOWS: [[u32; 2]; 14] = [
        [ALIAS | super::queue_progress::BASE, ALIAS | (super::queue_progress::BASE + super::queue_progress::BYTES)],
        [ALIAS | super::semaphore_progress::BASE, ALIAS | (super::semaphore_progress::BASE + super::semaphore_progress::BYTES)],
        [ALIAS | super::flag_progress::BASE, ALIAS | (super::flag_progress::BASE + super::flag_progress::BYTES)],
        [ALIAS | super::helper_progress::BASE, ALIAS | 0xb2_1000],
        [VFP_OWNER_A, VFP_OWNER_A + 4],
        [EXCEPTION_CLASS[0], EXCEPTION_CLASS[0] + 4],
        [EXCEPTION_CLASS[1], EXCEPTION_CLASS[1] + 4],
        [CORE1_SETTLED, CORE1_SETTLED + super::core1_regions::SAMPLED - super::core1_regions::DONE],
        [ALIAS | super::guard_progress::BACKUP_REQUESTS, (ALIAS | super::guard_progress::BACKUP_REQUESTS) + 4],
        [ALIAS | super::guard_progress::START_STATUS, (ALIAS | super::guard_progress::START_STATUS) + 4],
        DOMAIN_B_PAGES,
        B_KERNEL[0],
        B_KERNEL[1],
        B_KERNEL[2],
    ];
    /// The slot bytes rows fill.
    pub const ROWS: u32 = super::journal::STATE_OFFSET + super::journal::state::ROWS;
    pub const ROWS_END: u32 = super::journal::CRC_OFFSET;
    const _: () = assert!(TABLE >= super::task_progress::BASE + super::task_progress::BYTES);
}

/// The owned SD sector read's failures in `display_progress::CARD_READS` and the write's in `CARD_WRITES`, which every journal generation copies.
pub mod card_reads {
    /// The read has been entered.
    const ENTERED: u32 = 1 << 31;
    /// Reads refused although the card answered ready after the last try, saturating.
    const REFUSED: Count = Count { shift: 28, limit: 7 };
    /// Reads refused because the card stopped answering ready, saturating.
    const NEVER_READY: Count = Count { shift: 24, limit: 15 };
    /// Transfers that ended in an error interrupt or an error response, saturating.
    const REPORTED: Count = Count { shift: 18, limit: 63 };
    /// Transfers without an interrupt before the timeout, saturating.
    const SILENT: Count = Count { shift: 12, limit: 63 };
    /// The union of the controller's error status bits 0..11 over the reported failures.
    const ERRORS: u32 = 0x7ff;
    /// A write that would have damaged the root folder was refused.
    const ROOT_ENDANGERED: u32 = 1 << 11;

    struct Count {
        shift: u32,
        limit: u32,
    }

    impl Count {
        #[inline(always)]
        const fn raise(&self, word: u32) -> u32 {
            if word >> self.shift & self.limit == self.limit { word } else { word + (1 << self.shift) }
        }
    }

    #[inline(always)]
    pub const fn entered(before: u32) -> u32 {
        before | ENTERED
    }

    #[inline(always)]
    pub const fn refused(before: u32) -> u32 {
        REFUSED.raise(before)
    }

    #[inline(always)]
    pub const fn never_ready(before: u32) -> u32 {
        NEVER_READY.raise(before)
    }

    #[inline(always)]
    pub const fn reported(before: u32, errors: u16) -> u32 {
        REPORTED.raise(before) | errors as u32 & ERRORS
    }

    #[inline(always)]
    pub const fn silent(before: u32) -> u32 {
        SILENT.raise(before)
    }

    #[inline(always)]
    pub const fn root_endangered(before: u32) -> u32 {
        before | ROOT_ENDANGERED
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn full_counts_leave_the_other_fields_alone() {
            let mut word = 0;
            for _ in 0..300 {
                word = silent(reported(word, 1 << 5 | 1 << 12));
            }
            assert_eq!(word, 0x00ff_f020);
            for _ in 0..20 {
                word = refused(word);
            }
            assert_eq!(word, 0x70ff_f020);
            assert_eq!(entered(word), 0xf0ff_f020);
            assert_eq!(refused(never_ready(reported(silent(0), 1))), 0x1104_1001);
        }
    }
}

/// The journal's copies in the card area, written by Task 28 through the uncached alias.
pub mod journal_area_progress {
    pub const BASE: u32 = 0xb2_0c00;
    pub const ALIAS: u32 = 0x4000_0000;
    /// Bit n: the write of generation n's copy returned success in time. The camera does not read it back.
    pub const COPIES: u32 = BASE;
    /// `failure` of the one failure that ended the copies.
    pub const FAILURE: u32 = BASE + 4;
    pub const BYTES: u32 = 8;
    /// In the raw status of a transfer that took too long. A try had failed, and a write that returned success may not be on
    /// the card.
    pub const TOO_SLOW: u32 = 0x4000;

    /// The `Step`, the generation from bit 8 and, for a failed transfer, bit 31 with the low 15 bits of its raw status
    /// from bit 16. Status 0 is a volume that changed. Stock's driver reports a read whose four tries failed as good, so such a
    /// read is contents that are not as expected.
    pub const fn failure(generation: u32, step: Step, transfer: Option<u32>) -> u32 {
        generation << 8 | step as u32 | match transfer { Some(raw) => 1 << 31 | (raw & 0x7fff) << 16, None => 0 }
    }

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    #[repr(u32)]
    pub enum Step {
        /// Sector 0: a partition starts in the area.
        Table = 1,
        /// The marker is not whole.
        Marker = 2,
        /// The slot to be written holds a sector that is not ours.
        Target = 3,
        /// The record just written to the file is another one.
        Source = 4,
        Write = 5,
    }
    const _: () = assert!(BASE >= super::scheduler_progress::BASE + super::scheduler_progress::BYTES);
}

/// Per-engine storage of the S2 display commit path's pending state (`[PENDING_SLOT; 2]`), above the
/// FIFO guard's stacks. `PENDING_BUSY` holds one word per engine, nonzero while that engine's slot is in use.
pub mod display_storage {
    pub const BASE: u32 = 0xaf1000;
    pub const PENDING: u32 = BASE;
    pub const PENDING_SLOT: u32 = 0x240;
    pub const PENDING_BUSY: u32 = PENDING + 2 * PENDING_SLOT;
    pub const END: u32 = PENDING_BUSY + 8;
}

/// The S2 display units' progress words, written through the uncached alias by the owned display
/// code and read by Task 28. Each entry row is entered, returned, first entry tick, last entry tick
/// (tick cell `0x400c0800`).
pub mod display_progress {
    pub const BASE: u32 = 0xaece00;
    pub const BYTES: u32 = 0x200;
    pub const ALIAS: u32 = 0x4000_0000;
    pub const ENTRY_ROW_BYTES: u32 = 16;
    /// The scanout entries in stock publication order, then the frame step and the FIFO guard.
    pub const ENTRIES: u32 = 14;
    pub const SCANOUT_ISR_ONE: u32 = 0;
    pub const SCANOUT_ISR_ZERO: u32 = 1;
    pub const SCANOUT_SCHEDULER_REGISTER: u32 = 2;
    pub const SCANOUT_CAPTURE: u32 = 3;
    pub const SCANOUT_ITEM_CONFIGURATION: u32 = 4;
    pub const SCANOUT_RANGE_PACKET: u32 = 5;
    pub const SCANOUT_RANGE_ENABLED: u32 = 6;
    pub const SCANOUT_GROUP_OPTIONS: u32 = 7;
    pub const SCANOUT_COMMIT: u32 = 8;
    pub const SCANOUT_COMMIT_ZERO: u32 = 9;
    pub const SCANOUT_COMMIT_ONE: u32 = 10;
    pub const SCANOUT_BLANK: u32 = 11;
    pub const FRAME_STEP: u32 = 12;
    pub const FIFO_GUARD: u32 = 13;
    /// Bring-up words from here on.
    pub const BRING_UP: u32 = 0x100;
    /// The event of the last owned modal dispatch.
    pub const MODAL_LAST_EVENT: u32 = BRING_UP;
    /// The FIFO guard's last masked local (the contaminated FIFO-control upper half and the local).
    pub const GUARD_LAST_RESIDUE: u32 = BRING_UP + 0x04;
    /// Written by the file service, attaches counted from 1: the attach whose generation-2 transaction last
    /// started, and the last attach whose transaction refused before writing and returned the writer to Idle.
    pub const ATTACH_ORDINAL: u32 = BRING_UP + 0x08;
    pub const ATTACH_RELEASED: u32 = BRING_UP + 0x0c;
    /// Capture's bank-reset waits: started (low half) and expired (high half); timer counts the last one waited.
    pub const CAPTURE_RESETS: u32 = BRING_UP + 0x10;
    pub const CAPTURE_RESET_ELAPSED: u32 = BRING_UP + 0x14;
    /// Count, then the last result, of the first-capture commit registration.
    pub const COMMIT_REGISTRATIONS: u32 = BRING_UP + 0x18;
    pub const COMMIT_REGISTRATION_RESULT: u32 = BRING_UP + 0x1c;
    /// Count, then the last result, of interrupt handler configurations.
    pub const ISR_REGISTRATIONS: u32 = BRING_UP + 0x20;
    pub const ISR_REGISTRATION_RESULT: u32 = BRING_UP + 0x24;
    /// Timing+0x30 as the interrupt dispatch read it, first (with bit 31 set) and last.
    pub const ISR_TIMING_STATUS_FIRST: u32 = BRING_UP + 0x28;
    pub const ISR_TIMING_STATUS_LAST: u32 = BRING_UP + 0x2c;
    /// Commits that applied a pending image, and the tick of the first.
    pub const BUFFERS_PUBLISHED: u32 = BRING_UP + 0x30;
    pub const BUFFERS_PUBLISHED_FIRST_TICK: u32 = BRING_UP + 0x34;
    /// Commits whose pending apply was skipped because a commit it preempted held the engine's slot.
    pub const PENDING_SKIPS: u32 = BRING_UP + 0x38;
    /// Render unit words (S2c).
    pub const FRAME: u32 = 0x180;
    /// Owned modal dispatches (machine 75), and the last controller.
    pub const MODAL_DISPATCHES: u32 = FRAME;
    pub const MODAL_LAST_CONTROLLER: u32 = FRAME + 0x04;
    /// Presenter row calls (event 0x816 at every row), the last event and the tick of the first.
    pub const PRESENTER_CALLS: u32 = FRAME + 0x08;
    pub const PRESENTER_LAST_EVENT: u32 = FRAME + 0x0c;
    pub const PRESENTER_FIRST_TICK: u32 = FRAME + 0x10;
    /// Written by the witness leaf (`replacement/witness`) on core 0: its status word, the diagnostic stream word
    /// `0x40a5b5ec` as last sampled (frozen once the test terminal arms), and its lamp stores.
    pub const LAMP_CODE: u32 = FRAME + 0x14;
    pub const LAMP_START_TICK: u32 = FRAME + 0x18;
    pub const LAMP_STORES: u32 = FRAME + 0x1c;
    /// Owned timer words (K1), one row per domain's code, A at `TIMER` and B at `TIMER + TIMER_ROW_BYTES`:
    /// inserts refused on a linked entry (index word nonzero), inserts refused on a full arena, and the last
    /// refused entry.
    pub const TIMER: u32 = 0x140;
    pub const TIMER_ROW_BYTES: u32 = 0x10;
    pub const TIMER_LINKED: u32 = 0x00;
    pub const TIMER_EXHAUSTED: u32 = 0x04;
    pub const TIMER_LAST_ENTRY: u32 = 0x08;
    /// `card_reads`' word, the last of A's row.
    pub const CARD_READS: u32 = TIMER + 0x0c;
    /// The sector write's word in the same form, the last of B's row.
    pub const CARD_WRITES: u32 = CARD_READS + TIMER_ROW_BYTES;
    const _: () = assert!(CARD_READS == TIMER + TIMER_LAST_ENTRY + 4 && CARD_READS + 4 == TIMER + TIMER_ROW_BYTES);
    const _: () = assert!(TIMER >= BRING_UP + 0x3c && TIMER + 2 * TIMER_ROW_BYTES <= FRAME);
    /// The owned LCD register write (0x6d3e64, Task 34). `PANEL_LAST_WRITE` is register << 16 | value.
    pub const PANEL_WRITE: u32 = 0x1c0;
    pub const PANEL_WRITES_ENTERED: u32 = PANEL_WRITE;
    pub const PANEL_WRITES_RETURNED: u32 = PANEL_WRITE + 0x04;
    pub const PANEL_WRITE_FIRST_TICK: u32 = PANEL_WRITE + 0x08;
    pub const PANEL_WRITE_LAST_TICK: u32 = PANEL_WRITE + 0x0c;
    pub const PANEL_LAST_WRITE: u32 = PANEL_WRITE + 0x10;
    pub const PANEL_LAST_RESIDUE: u32 = PANEL_WRITE + 0x14;
    pub const PANEL_CONFIGURE_FAILURES: u32 = PANEL_WRITE + 0x18;
    pub const PANEL_LAST_RESULT: u32 = PANEL_WRITE + 0x1c;
    const _: () = assert!(PANEL_WRITE >= LAMP_STORES + 4 && PANEL_LAST_RESULT + 4 <= BYTES);
}

/// Which calls of the persistence guard's entries count as refusals. Entry numbers index
/// `xm1_persistence_guard::ENTRIES`.
pub mod guard_refusal {
    pub const ENTRIES: u32 = 21;
    /// The backup-register writer `0x6a59b8`, whose guard lets the listed writes through.
    pub const BACKUP_WRITE: u32 = 17;
    /// The FIFO-control mask, which corrects a store.
    pub const FIFO_CONTROL: u32 = 19;
    /// Backup-register writes a healthy start-up asks for, all let through.
    pub const BACKUP_REQUESTS_EXPECTED: u32 = 3;

    /// Whether a call of `entry` is a refusal: `let_through` when stock's function ran, `requests` the entry's calls so
    /// far with this one.
    pub const fn counts(entry: u32, let_through: bool, requests: u32) -> bool {
        match entry {
            FIFO_CONTROL => false,
            BACKUP_WRITE => !let_through || requests > BACKUP_REQUESTS_EXPECTED,
            _ => true,
        }
    }
}

/// Owned data-queue and fixed-pool counters (K2) in the fixed bank, one block per object domain, written
/// through the uncached alias under that domain's object lock.
pub mod queue_progress {
    pub const BASE: u32 = 0xb1_8000;
    pub const ALIAS: u32 = 0x4000_0000;
    /// Staged with the owned queues; an image without them reads 0 here.
    pub const MAGIC: u32 = u32::from_le_bytes(*b"QPG1");
    pub const MAGIC_WORD: u32 = BASE;
    pub const DOMAIN: u32 = 0x10;
    pub const DOMAIN_BYTES: u32 = 0x400;
    /// One word per channel 1..=`CHANNEL_COUNT`: ring high water in bits 0..8, poll sends dropped on a full
    /// ring in bits 16..32 (saturating).
    pub const CHANNELS: u32 = 0;
    pub const CHANNEL_COUNT: u32 = 120;
    pub const HIGH_WATER_MASK: u32 = 0xff;
    pub const DROP_SHIFT: u32 = 16;
    /// One word per pool 1..=`POOL_COUNT`: `+0x170` takes from a pool whose exists word is 0 in bits 0..8,
    /// releases the C1 body refuses in bits 8..16, `-50` exhaustions in bits 16..32 (each saturating).
    pub const POOLS: u32 = CHANNELS + 4 * CHANNEL_COUNT;
    pub const POOL_COUNT: u32 = 122;
    pub const PLACEHOLDER_SHIFT: u32 = 0;
    pub const DIVERGENT_RELEASE_SHIFT: u32 = 8;
    pub const EXHAUSTION_SHIFT: u32 = 16;
    /// The domain summary the journal copies. A tally word is a saturating count in its low half and the id it
    /// last counted in its high half.
    pub const SUMMARY: u32 = POOLS + 4 * POOL_COUNT;
    pub const SUMMARY_WORDS: u32 = 8;
    /// Tally of poll sends dropped on a full ring, by channel.
    pub const DROPS: u32 = SUMMARY;
    /// The highest-water channel | its high water << 16.
    pub const HIGHEST_WATER: u32 = SUMMARY + 0x04;
    /// The first four channels with drops, one byte each from the low byte.
    pub const DROPPING: u32 = SUMMARY + 0x08;
    /// Tallies by pool: placeholder takes, exhaustions, divergent releases, and creates whose stock end word
    /// differs from the C1 body's.
    pub const PLACEHOLDERS: u32 = SUMMARY + 0x0c;
    pub const EXHAUSTIONS: u32 = SUMMARY + 0x10;
    pub const DIVERGENT_RELEASES: u32 = SUMMARY + 0x14;
    pub const DIVERGENT_CREATES: u32 = SUMMARY + 0x18;
    /// The control variants' count of gate-channel sends or allocations.
    pub const CONTROL: u32 = SUMMARY + 0x1c;
    pub const BYTES: u32 = DOMAIN + 2 * DOMAIN_BYTES;
    const _: () = assert!(SUMMARY + 4 * SUMMARY_WORDS <= DOMAIN_BYTES && CONTROL == SUMMARY + 4 * (SUMMARY_WORDS - 1));
}

/// Owned semaphore counters (K3) in the fixed bank, one block per object domain written under that domain's
/// object lock, and the entry domain A's last-waited table, written through the uncached alias.
pub mod semaphore_progress {
    pub const BASE: u32 = 0xb1_a000;
    pub const ALIAS: u32 = 0x4000_0000;
    /// Staged with the owned semaphores; an image without them reads 0 here.
    pub const MAGIC: u32 = u32::from_le_bytes(*b"SPG1");
    pub const MAGIC_WORD: u32 = BASE;
    /// One byte per entry-domain task slot 1..=`TASK_SLOTS`: the semaphore its last wait, timed wait or poll named.
    pub const LAST_WAITED: u32 = 0x10;
    pub const TASK_SLOTS: u32 = 120;
    pub const DOMAIN: u32 = 0x100;
    pub const DOMAIN_BYTES: u32 = 0x410;
    /// One word per semaphore 1..=`SEMAPHORE_COUNT`: waits that blocked in bits 0..16, timed waits that ended
    /// with -50 in bits 16..24, signals refused at the maximum in bits 24..32 (each saturating).
    pub const ROWS: u32 = 0;
    pub const SEMAPHORE_COUNT: u32 = 250;
    pub const BLOCKED_MASK: u32 = 0xffff;
    pub const TIMEOUT_SHIFT: u32 = 16;
    pub const OVERFLOW_SHIFT: u32 = 24;
    /// The domain summary the journal copies. A tally word is a saturating count in its low half and the
    /// semaphore it last counted in its high half.
    pub const SUMMARY: u32 = ROWS + 4 * SEMAPHORE_COUNT;
    pub const SUMMARY_WORDS: u32 = 8;
    pub const BLOCKED: u32 = SUMMARY;
    pub const TIMEOUTS: u32 = SUMMARY + 0x04;
    /// Task-form signals that readied a waiter in the low half, handler signals admitted in the high half.
    pub const WAKES: u32 = SUMMARY + 0x08;
    /// Tally of deletes that found waiters, which stay linked as stock leaves them.
    pub const DELETES_WITH_WAITERS: u32 = SUMMARY + 0x0c;
    /// The longest waiter queue a blocking wait left | its semaphore << 16.
    pub const DEEPEST: u32 = SUMMARY + 0x10;
    /// The entry-domain task slot of the last timed wait that ended with -50 | its semaphore << 16.
    pub const LAST_TIMEOUT: u32 = SUMMARY + 0x14;
    pub const OVERFLOWS: u32 = SUMMARY + 0x18;
    /// The control variants' count of altered operations.
    pub const CONTROL: u32 = SUMMARY + 0x1c;
    pub const BYTES: u32 = DOMAIN + 2 * DOMAIN_BYTES;
    const _: () = assert!(LAST_WAITED + TASK_SLOTS <= DOMAIN && SUMMARY + 4 * SUMMARY_WORDS <= DOMAIN_BYTES);
    const _: () = assert!(CONTROL == SUMMARY + 4 * (SUMMARY_WORDS - 1));
    const _: () = assert!(BASE >= super::queue_progress::BASE + super::queue_progress::BYTES);
}

/// Owned event-flag counters (K4) in the fixed bank, one block per object domain written under that domain's
/// object lock through the uncached alias. `[BASE, BASE + WINDOW_BYTES)` is the USB witness window.
pub mod flag_progress {
    pub const BASE: u32 = 0xb1_e000;
    pub const ALIAS: u32 = 0x4000_0000;
    /// Staged with the owned flags, followed by the image's build id; an image without them reads 0 here.
    pub const MAGIC: u32 = u32::from_le_bytes(*b"FPG1");
    pub const MAGIC_WORD: u32 = BASE;
    pub const BUILD: u32 = 0x04;
    /// Per object domain, A then B. A tally word is a saturating count in its low half and the flag it last
    /// counted in its high half.
    pub const SUMMARY: u32 = 0x08;
    pub const SUMMARY_WORDS: u32 = 10;
    pub const SUMMARY_BYTES: u32 = 4 * SUMMARY_WORDS;
    /// Waits that blocked.
    pub const BLOCKED: u32 = 0x00;
    /// Timed waits that ended with -50, the timeout-0 refusal included.
    pub const TIMEOUTS: u32 = 0x04;
    /// Task sets that released a waiter in the low half, handler sets that released one in the high half.
    pub const WAKES: u32 = 0x08;
    /// Task sets admitted in the low half, handler sets admitted in the high half.
    pub const SETS: u32 = 0x0c;
    /// Waits and polls refused with -28 because the flag already had a waiter.
    pub const SECOND_WAITERS: u32 = 0x10;
    /// Deletes that found a waiter, which stays linked as stock leaves it.
    pub const DELETES_WITH_WAITER: u32 = 0x14;
    /// Timed waits with a finite timeout.
    pub const FINITE_WAITS: u32 = 0x18;
    /// Handler sets that released a waiter whose domain differs from the flag's.
    pub const HANDLER_DOMAIN: u32 = 0x1c;
    /// The entry-domain task slot of the last timed wait that ended with -50 | its flag << 16.
    pub const LAST_TIMEOUT: u32 = 0x20;
    /// The control variants' count of examined operations.
    pub const CONTROL: u32 = 0x24;
    /// Domain A flags with a row here: Task 28's SD completions, Task 72's flag (set by Task 71) and Task 73's.
    pub const NAMED: u32 = SUMMARY + 2 * SUMMARY_BYTES;
    pub const NAMED_FLAGS: [u32; 3] = [28, 72, 73];
    /// The pattern after the last owned operation, the wanted mask of the waiter it left blocked (0 for none), and
    /// copies of the flag's row words.
    pub const NAMED_ROW_BYTES: u32 = 16;
    pub const WINDOW_BYTES: u32 = NAMED + NAMED_ROW_BYTES * NAMED_FLAGS.len() as u32;
    /// Per object domain, one row of two words per flag 1..=`FLAG_COUNT`: word 0 holds waits and polls in bits
    /// 0..16 and sets in bits 16..32; word 1 holds waits that blocked in bits 0..16, timed waits that ended with -50
    /// in bits 16..24 and handler sets that released a waiter in bits 24..32 (each saturating).
    pub const ROWS: u32 = 0x100;
    pub const FLAG_COUNT: u32 = 120;
    pub const ROW_BYTES: u32 = 8;
    pub const SETS_SHIFT: u32 = 16;
    pub const TIMEOUT_SHIFT: u32 = 16;
    pub const HANDLER_WAKE_SHIFT: u32 = 24;
    pub const BYTES: u32 = ROWS + 2 * FLAG_COUNT * ROW_BYTES;
    const _: () = assert!(CONTROL == 4 * (SUMMARY_WORDS - 1) && WINDOW_BYTES <= 248 && WINDOW_BYTES <= ROWS);
    const _: () = assert!(BASE >= super::semaphore_progress::BASE + super::semaphore_progress::BYTES);
}

/// Owned domain-A wait-helper counters (K5) in the fixed bank, written through the uncached alias with interrupts
/// masked on core 0. `[BASE, BASE + WINDOW_BYTES)` is the USB witness window.
pub mod helper_progress {
    pub const BASE: u32 = 0xb2_0000;
    pub const ALIAS: u32 = 0x4000_0000;
    /// Staged with the owned helpers, followed by the image's build id; an image without them reads 0 here.
    pub const MAGIC: u32 = u32::from_le_bytes(*b"HPG1");
    pub const MAGIC_WORD: u32 = BASE;
    pub const BUILD: u32 = 0x04;
    /// The return address of the latest helper call, stored by the entry stub at the helper's stock address.
    pub const CALLER: u32 = 0x08;
    pub const SUMMARY: u32 = 0x0c;
    pub const SUMMARY_WORDS: u32 = 14;
    /// `0x44568` calls.
    pub const RELEASES: u32 = 0x00;
    /// Releases that removed an armed timer.
    pub const RELEASE_TIMERS: u32 = 0x04;
    /// Releases that took the terminate-pending path (`T+0x24`).
    pub const RELEASE_TERMINATES: u32 = 0x08;
    /// Releases that applied a pending priority (`T+0x28`).
    pub const RELEASE_PRIORITIES: u32 = 0x0c;
    /// Releases that left the task suspended (state 4).
    pub const RELEASE_SUSPENDED: u32 = 0x10;
    /// Releases that returned nonzero ("ready changed").
    pub const RELEASE_CHANGED: u32 = 0x14;
    /// `0x44744` calls.
    pub const FORCED: u32 = 0x18;
    /// `0x44800` calls in the low half, `0x448e4` calls in the high half, each saturating.
    pub const ENQUEUES: u32 = 0x1c;
    /// Arms that armed a timer (timeout > 0), through `0x448e4` or `0x444e4`.
    pub const ARMS: u32 = 0x20;
    /// The latest armed deadline minus the tick it was armed at.
    pub const LAST_ARM: u32 = 0x24;
    /// Enqueues into a non-empty queue: FIFO in the low half, priority-ordered in the high half, each saturating.
    pub const NONEMPTY: u32 = 0x28;
    /// Releases (both kinds) whose wait-block pointer was 0 in the low half, whose task state lacked WAIT in the
    /// high half, each saturating. The release proceeds as stock's does.
    pub const ANOMALIES: u32 = 0x2c;
    /// The control variants' count of examined operations.
    pub const CONTROL: u32 = 0x30;
    /// Helper calls whose return address found no free `SITES` row.
    pub const OTHER_SITES: u32 = 0x34;
    /// One row per `GATE_TASKS` entry (domain A task slots): the task's last helper operation as caller return
    /// address (bits 0..24) | helper id << 24, then the A tick it ran at.
    pub const GATE: u32 = SUMMARY + 4 * SUMMARY_WORDS;
    pub const GATE_TASKS: [u32; 5] = [1, 28, 34, 59, 73];
    pub const GATE_ROW_BYTES: u32 = 8;
    /// Helper ids in `GATE` rows.
    pub const HELPER_RELEASE: u32 = 1;
    pub const HELPER_FORCED: u32 = 2;
    pub const HELPER_ENQUEUE: u32 = 3;
    pub const HELPER_TIMED_ENQUEUE: u32 = 4;
    pub const HELPER_ARM: u32 = 5;
    /// `SITE_ROWS` rows of caller return address and calls, claimed in first-call order.
    pub const SITES: u32 = GATE + GATE_ROW_BYTES * GATE_TASKS.len() as u32;
    pub const SITE_ROWS: u32 = 16;
    pub const SITE_ROW_BYTES: u32 = 8;
    pub const WINDOW_BYTES: u32 = SITES + SITE_ROWS * SITE_ROW_BYTES;
    pub const BYTES: u32 = WINDOW_BYTES;
    /// With K5's `usb-rows` build, `GATE` rows for the USB tasks' slots, after the USB witness window.
    pub const USB_GATE: u32 = WINDOW_BYTES;
    pub const USB_TASKS: [u32; 2] = [2, 7];
    pub const USB_END: u32 = USB_GATE + GATE_ROW_BYTES * USB_TASKS.len() as u32;
    const _: () = assert!(OTHER_SITES == 4 * (SUMMARY_WORDS - 1) && WINDOW_BYTES <= 248);
    const _: () = assert!(BASE + USB_END <= super::own_first_progress::BASE);
    const _: () = assert!(BASE >= super::flag_progress::BASE + super::flag_progress::BYTES);
}

/// Owned own-first counters (K6) in the fixed bank, written through the uncached alias by exclusive pairs, and only
/// when the CP14 core identity reads 0x4003 (core 0). `[BASE, BASE + WINDOW_BYTES)` is the USB witness window.
pub mod own_first_progress {
    pub const BASE: u32 = 0xb2_0100;
    pub const ALIAS: u32 = 0x4000_0000;
    /// Staged with the owned slots, followed by the image's build id; an image without them reads 0 here.
    pub const MAGIC: u32 = u32::from_le_bytes(*b"OFP1");
    pub const MAGIC_WORD: u32 = BASE;
    pub const BUILD: u32 = 0x04;
    /// Core-0 calls of A `+0x1618`, `+0x148` and `+0x16c`, in that order, each wrapping.
    pub const CORE_INDEX: u32 = 0x08;
    pub const CONTEXT: u32 = 0x0c;
    pub const TASK_ID: u32 = 0x10;
    /// The control variants' count of examined calls.
    pub const CONTROL: u32 = 0x14;
    pub const WINDOW_BYTES: u32 = 0x18;
    pub const BYTES: u32 = WINDOW_BYTES;
    const _: () = assert!(BASE >= super::helper_progress::BASE + super::helper_progress::BYTES);
}

/// Owned domain-A task-service counters (K7a) in the fixed bank, written through the uncached alias by the S3a, S3b
/// and S3c bodies with interrupts masked and the scheduler lock held. Every domain A task service runs on core 0.
/// `[BASE, BASE + WINDOW_BYTES)` is the USB witness window.
pub mod task_progress {
    pub const BASE: u32 = 0xb2_0200;
    pub const ALIAS: u32 = 0x4000_0000;
    /// Staged with the owned services, followed by the image's build id; an image without them reads 0 here.
    pub const MAGIC: u32 = u32::from_le_bytes(*b"TKP1");
    pub const MAGIC_WORD: u32 = BASE;
    pub const BUILD: u32 = 0x04;
    /// One row per `GATE_TASKS` entry (domain A task slots): the last K7a operation on the task as slot offset
    /// (bits 0..16) | outcome << 16, then two words that stay zero. The task is the one the service names or, for
    /// sleep, exit, rotation and dispatch disable and enable, the running task.
    pub const GATE: u32 = 0x08;
    pub const GATE_TASKS: [u32; 7] = [1, 28, 34, 59, 71, 72, 73];
    pub const GATE_ROW_BYTES: u32 = 12;
    /// The counts from here to `PEER_LAST` and from `CALLS` to the window's end are words, each wrapping. Each call
    /// adds to one: `PEER_CALLS`; else `DISPATCH_REQUESTS`, `ROTATIONS` or `NESTED_DISABLES`; else its outcome's
    /// count; else its `CALLS` word.
    /// Wakes (`+0x2c`, `+0x30`) that readied a sleeper without a delayed-dispatch request.
    pub const READIED: u32 = GATE + GATE_ROW_BYTES * GATE_TASKS.len() as u32;
    /// Wakes that set the queued-wakeup bit (T+0x0e bit 1).
    pub const QUEUED: u32 = READIED + 0x04;
    /// Sleeps (`+0x24`) that consumed a queued wakeup.
    pub const CONSUMED: u32 = READIED + 0x08;
    pub const BLOCKED: u32 = READIED + 0x0c;
    /// Blocked sleeps that resumed with 0; with another result (-49 forced release).
    pub const RESUMED: u32 = READIED + 0x10;
    pub const RELEASED: u32 = READIED + 0x14;
    /// `+0x30` wakes that readied a sleeper and requested delayed dispatch (A 0x400546d8 stored 1).
    pub const DISPATCH_REQUESTS: u32 = READIED + 0x18;
    /// Rotations (`+0x11c`, `+0x120`, `+0x124`; `+0x118` has no room for the count) whose stock rotate result was
    /// nonzero: the selected task changed with dispatch enabled.
    pub const ROTATIONS: u32 = READIED + 0x1c;
    /// Wakes refused with -41 or -43 under the lock.
    pub const WAKE_REFUSALS: u32 = READIED + 0x20;
    /// `+0x140` calls that found dispatch already disabled.
    pub const NESTED_DISABLES: u32 = READIED + 0x24;
    /// Calls under the lock that name a domain B task or select domain B.
    pub const PEER_CALLS: u32 = READIED + 0x28;
    /// The last one's slot offset.
    pub const PEER_LAST: u32 = READIED + 0x2c;
    /// The control variants' count of examined calls.
    pub const CONTROL: u32 = READIED + 0x30;
    /// Calls that reached the scheduler lock and added to no outcome or flag count, one word per `ENTRIES` slot, then
    /// one for the 15 other K7a entries.
    pub const CALLS: u32 = READIED + 0x34;
    pub const ENTRIES: [u32; 9] = [0x14, 0x11c, 0x140, 0x144, 0x0c, 0x2c, 0x30, 0x20, 0x24];
    pub const WINDOW_BYTES: u32 = CALLS + 4 * (ENTRIES.len() as u32 + 1);
    pub const BYTES: u32 = WINDOW_BYTES;
    /// `GATE` row outcomes.
    pub const OUTCOME_DONE: u32 = 0;
    pub const OUTCOME_READIED: u32 = 1;
    pub const OUTCOME_QUEUED: u32 = 2;
    pub const OUTCOME_CONSUMED: u32 = 3;
    pub const OUTCOME_BLOCKED: u32 = 4;
    pub const OUTCOME_REFUSED: u32 = 5;
    /// A blocked sleep resumed with 0; with another result.
    pub const OUTCOME_RESUMED: u32 = 6;
    pub const OUTCOME_RELEASED: u32 = 7;
    const _: () = assert!(READIED == 0x5c && WINDOW_BYTES == 0xb8 && WINDOW_BYTES <= 248);
    const _: () = assert!(BASE >= super::own_first_progress::BASE + super::own_first_progress::BYTES);
}

/// Owned domain-A task-record counters (K7c) in the fixed bank, written through the uncached alias by the `+0x0` and
/// `+0x4` bodies with interrupts masked, right after the mask and again before the restore. A create that faults
/// leaves `ENTERED` naming it and `RETURNED` naming the call before. `[BASE, BASE + WINDOW_BYTES)` is the USB witness
/// window; the journal table copies the words from `CALLS` on.
pub mod task_record_progress {
    pub const BASE: u32 = 0xb2_0400;
    pub const ALIAS: u32 = 0x4000_0000;
    /// Staged with the owned bodies, followed by the image's build id; an image without them reads 0 here.
    pub const MAGIC: u32 = u32::from_le_bytes(*b"TRP1");
    pub const MAGIC_WORD: u32 = BASE;
    pub const BUILD: u32 = 0x04;
    /// Creates entered in bits 0..16, deletes entered in bits 16..32.
    pub const CALLS: u32 = 0x08;
    pub const DELETE_CALL: u32 = 1 << 16;
    /// The last published create's slot in bits 0..16, published creates in bits 16..32.
    pub const CREATED: u32 = 0x0c;
    /// The call in progress: `OP_*` << 24 | r0 bits 0..24 (slot, then the class byte).
    pub const ENTERED: u32 = 0x10;
    /// The last call returned: `OP_*` << 24 | status byte << 16 | slot.
    pub const RETURNED: u32 = 0x14;
    /// One saturating byte per `Difference`, in its discriminant order: id out of range, priority out of range,
    /// stack bytes wrap, create live record, then create stale binding, delete live record, delete stale binding,
    /// delete missing definition.
    pub const DIFFERENCES: u32 = 0x18;
    pub const DIFFERENCE_COUNT: u32 = 8;
    pub const WINDOW_BYTES: u32 = DIFFERENCES + DIFFERENCE_COUNT;
    pub const BYTES: u32 = WINDOW_BYTES;
    pub const OP_CREATE: u32 = 1;
    pub const OP_RESET: u32 = 2;
    pub const OP_CLEAR: u32 = 3;
    const _: () = assert!(WINDOW_BYTES == 0x20);
    const _: () = assert!(BASE >= super::task_progress::BASE + super::task_progress::BYTES);
}

/// Owned domain-A cyclic counters (K8) in the fixed bank, written through the uncached alias on core 0: create and
/// delete inside their mask, admitted start and stop under the scheduler lock, expiry inside K1's tick before the lock
/// is released, and start and stop refusals with I as the caller left it. Each entry call adds one to exactly one
/// counter, chosen by its outcome, and stores at most one other word. `[BASE, BASE + WINDOW_BYTES)` is the USB witness
/// window. K7b's page is at 0xb20300 and K7c's at 0xb20400.
pub mod cyclic_progress {
    pub const BASE: u32 = 0xb2_0500;
    pub const ALIAS: u32 = 0x4000_0000;
    /// Staged with the owned entries, followed by the image's build id; an image without them reads 0 here.
    pub const MAGIC: u32 = u32::from_le_bytes(*b"CYP1");
    pub const MAGIC_WORD: u32 = BASE;
    pub const BUILD: u32 = 0x04;
    /// Calls counted nowhere else (not a hazard or refusal), a wrapping byte each: create, delete, start and stop from
    /// bit 0 up.
    pub const CALLS: u32 = 0x08;
    pub const CALL_CREATE: u32 = 0;
    pub const CALL_DELETE: u32 = 8;
    pub const CALL_START: u32 = 16;
    pub const CALL_STOP: u32 = 24;
    /// Expiries of domain-A slots without a row, wrapping.
    pub const OTHER_EXPIRIES: u32 = 0x0c;
    /// Calls with a stock behaviour the owned entries keep, a wrapping byte each: deletes of a cyclic whose control was active
    /// (stock leaves its timer armed), creates with a zero period (each expiry of the cyclic re-arms at its own
    /// deadline), create and delete ids whose low half is outside 1..=64 (refused, the one difference from stock,
    /// which indexes outside the table), and start and stop calls naming domain B.
    pub const HAZARDS: u32 = 0x10;
    pub const HAZARD_ACTIVE_DELETE: u32 = 0;
    pub const HAZARD_ZERO_PERIOD: u32 = 8;
    pub const HAZARD_RANGE: u32 = 16;
    pub const HAZARD_PEER: u32 = 24;
    /// One row per slot `FIRST_ROW_SLOT..FIRST_ROW_SLOT + ROW_COUNT` of domain A: expiries (wrapping), the A tick of
    /// the last expiry, then the last create, delete, start or stop as `OP_*` (bits 0..3) | the control's active word
    /// nonzero after it (bit 3) | the A tick it ran at << 8. Image 4's callback registry takes cyclic slots from 64
    /// down.
    pub const ROWS: u32 = 0x14;
    pub const FIRST_ROW_SLOT: u32 = 57;
    pub const ROW_COUNT: u32 = 8;
    pub const ROW_BYTES: u32 = 12;
    pub const ROW_EXPIRY_TICK: u32 = 4;
    pub const ROW_OP: u32 = 8;
    pub const ROW_ACTIVE: u32 = 1 << 3;
    pub const ROW_TICK_SHIFT: u32 = 8;
    pub const OP_CREATE: u32 = 1;
    pub const OP_DELETE: u32 = 2;
    pub const OP_START: u32 = 3;
    pub const OP_STOP: u32 = 4;
    /// Calls that returned a refusal (start and stop -25, -18 or -42; create -41), a wrapping byte each in `CALLS`'
    /// order.
    pub const REFUSALS: u32 = ROWS + ROW_COUNT * ROW_BYTES;
    /// The last refusal's code.
    pub const LAST_REFUSAL: u32 = REFUSALS + 0x04;
    /// Boot calls, a wrapping byte each: configure, then initialize.
    pub const BOOT: u32 = LAST_REFUSAL + 0x04;
    pub const BOOT_CONFIGURE: u32 = 0;
    pub const BOOT_INITIALIZE: u32 = 8;
    /// The control variants' count of examined calls.
    pub const CONTROL: u32 = BOOT + 0x04;
    pub const WINDOW_BYTES: u32 = CONTROL + 0x04;
    pub const BYTES: u32 = WINDOW_BYTES;
    const _: () = assert!(OP_STOP == OP_START + 1 && CALL_STOP == CALL_START + 8 && CALL_DELETE == CALL_CREATE + 8);
    const _: () = assert!(REFUSALS == 0x74 && WINDOW_BYTES == 0x84 && WINDOW_BYTES <= 248);
    const _: () = assert!(BASE >= super::task_progress::BASE + super::task_progress::BYTES);
}

/// The witness state (`replacement/witness`) in the K form: core 0's block at `BASE` and core 1's at `CORE1`, both
/// written through the uncached alias. The stager writes the magic, build id and configuration words; the rest is
/// zero-backed. `[BASE, BASE + WINDOW_BYTES)` is the USB witness window.
pub mod witness_progress {
    pub const BASE: u32 = 0xb2_0600;
    pub const CORE1: u32 = 0xb2_0700;
    pub const ALIAS: u32 = 0x4000_0000;
    pub const MAGIC: u32 = u32::from_le_bytes(*b"WTN1");
    pub const MAGIC_WORD: u32 = BASE;
    /// The lamp's level, 1 lit, and its owner, 0 the tick leaf, in core 0's block.
    pub const LAMP_LEVEL: u32 = BASE + 0x18;
    pub const LAMP_STORES: u32 = BASE + 0x1c;
    pub const HALF_BIT: u32 = BASE + 0x08;
    pub const CORE1_FAULT_STEP: u32 = CORE1 + 0x30;
    /// Core 1's fault count, in the low half.
    pub const FAULTS_B: u32 = BASE + 0x4c;
    pub const LAMP_OWNER: u32 = BASE + 0x34;
    /// Core 0's phase, and its values while core 0's leaf sends nothing.
    pub const LAMP_PHASE: u32 = BASE + 0x20;
    pub const LAMP_IDLE_PHASES: [u32; 3] = [1, 3, 5];
    /// The owner word while code of core 0 other than its tick leaf stores to the lamp.
    pub const LAMP_OWNER_CORE0: u32 = 2;
    pub const WINDOW_BYTES: u32 = 0x100;
    pub const BYTES: u32 = WINDOW_BYTES;
    pub const CORE1_BYTES: u32 = 0x100;
    /// Where the witness code is linked, above both blocks.
    pub const BANK: u32 = 0xb2_5000;
    pub const BANK_END: u32 = 0xb2_6000;
    const _: () = assert!(BASE >= super::task_progress::BASE + super::task_progress::BYTES);
    const _: () = assert!(CORE1 >= BASE + BYTES && BANK >= CORE1 + CORE1_BYTES);
    const _: () = assert!(BASE >= super::task_record_progress::BASE + super::task_record_progress::BYTES);
}

/// The armed outputs and the path that switches them off (`replacement/witness/src/off.rs`). Every access goes through the
/// uncached alias.
pub mod switch_off_progress {
    pub const BASE: u32 = 0xb2_0fc0;
    pub const ALIAS: u32 = 0x4000_0000;
    /// A word per class of output, 0 while nothing of it is on: `ARMED_BIT` with the tick by which it must be off again in
    /// the low 30 bits. Core 0 sets a word that is 0, before it switches the output on.
    pub const ARMED: u32 = 0x00;
    pub const SHUTTER: u32 = 0;
    pub const LENS: u32 = 1;
    pub const CHARGER: u32 = 2;
    pub const CLEANING: u32 = 3;
    /// The shutter motors' reset at the start of live view. From its tick on, core 0's tick clears the word once both motors
    /// stand, and `RESET_GRACE_TICKS` later in any case. A later attempt stores a new tick over it.
    pub const MOTOR_RESET: u32 = 4;
    pub const CLASSES: u32 = 5;
    pub const ARMED_BIT: u32 = 1 << 31;
    /// In the shutter's word, set by core 0's tick once it has seen the shot running.
    pub const SEEN_BIT: u32 = 1 << 30;
    /// In the lens's word, set by core 0's tick with the lens's supply off. The owner then closes the link; the word stays set.
    pub const EXPIRED_BIT: u32 = 1 << 30;
    pub const FLAG_BITS: u32 = 2;
    /// From a lens drive's command to its completion: 3 s, or twice the longest drive ST2 times if that is more.
    pub const LENS_DRIVE_TICKS: u32 = 300;
    /// From each `0x3f26` and `0x3f27`.
    pub const RESET_WATCH_TICKS: u32 = 300;
    /// Stock's three attempts take 2.3 s in the emulator.
    pub const RESET_GRACE_TICKS: u32 = 300;
    /// One motor's run in a shot. A placeholder for the emulator until ST1 has measured it. A run in a reset has no limit.
    pub const SHOT_DRIVE_TICKS: u32 = 45;
    /// The core that switches off, plus one, from `OWNER_SHIFT`, and its step below; 0 before.
    pub const CLAIM: u32 = 0x14;
    pub const OWNER_SHIFT: u32 = 8;
    pub const STEP_MASK: u32 = 0xff;
    /// The power hold's register as read back after its release.
    pub const HOLD: u32 = 0x18;
    /// The same word before a claim, kept by core 0's tick: `HELD_BIT` once the hold has read 1, `BEGUN_BIT` once stock's
    /// switch-off has begun, with `guard_progress::BACKUP_REQUESTS` of that moment in the low half, and `RELEASED_BIT` once it
    /// has released the hold.
    pub const SWITCH_OFF: u32 = HOLD;
    pub const BEGUN_BIT: u32 = 1 << 31;
    pub const RELEASED_BIT: u32 = 1 << 30;
    /// The known outputs have been driven low after that release.
    pub const LOW_BIT: u32 = 1 << 29;
    pub const HELD_BIT: u32 = 1 << 28;
    /// A reset's word was cleared by time, with a motor still commanded to run.
    pub const RESET_LATE_BIT: u32 = 1 << 27;
    /// `off::PARTS_DONE` has changed since the switch-off began, so stock has asked its parts to stop.
    pub const ASKED_BIT: u32 = 1 << 26;
    /// `off::PARTS_DONE` at the last tick of the switch-off, from this bit.
    pub const PARTS_SHIFT: u32 = 16;
    /// `off::Cause`, and from `FAULTED_SHIFT` a bit per step that faulted.
    pub const CAUSE: u32 = 0x1c;
    pub const FAULTED_SHIFT: u32 = 8;
    /// With `off::Cause::StillPowered`, which has no steps: the backup guard refused a call in this boot, and the
    /// switch-off was seen to begin, with the guard's calls since then in bits 8 to 15.
    pub const CAUSE_REFUSED: u32 = 1 << 16;
    pub const CAUSE_BEGUN: u32 = 1 << 17;
    /// Also with it: the hold read 1 in this boot. Without this bit the frame's hold word says nothing about a release.
    pub const CAUSE_HELD: u32 = 1 << 18;
    /// Also with it: `RESET_LATE_BIT`.
    pub const CAUSE_RESET_LATE: u32 = 1 << 19;
    /// Also with it: the parts that had answered, from this bit.
    pub const CAUSE_PARTS_SHIFT: u32 = 20;
    /// The frame's third word. Before a claim, the tick at which `off::still_powered` began to count, else 0.
    pub const DETAIL: u32 = 0x20;
    /// Ticks in a row stock's last command let each motor run, motor A in the low half. Bit 31 says that they count with the
    /// shutter armed; both start at 0 when that changes.
    pub const RUNS: u32 = 0x24;
    /// In the same word once the path is claimed: the core that found the other's claim has set the outputs idle.
    pub const PARKED_BIT: u32 = 1 << 15;
    /// All ticks since the boot at which a motor's pins differed in the low half, and above them the longest run with the
    /// shutter not armed.
    pub const UNEQUAL_TICKS: u32 = 0x28;
    /// Five words of pad levels (`off::read_back`).
    pub const READBACK: u32 = 0x2c;
    pub const BYTES: u32 = 0x40;
    const _: () = assert!(BASE + BYTES <= 0xb2_1000);

    /// The level registers of the shutter's motors and stock's last commands to them, as core 0's tick read them: the changes
    /// seen in the low half, the last levels, then the first `LOG_ENTRIES` changes, a tick and the levels each. Levels are
    /// port 3's low half above port 1's. A tick or count carries motor A's command (1 runs, 2 both pins high, 0 both low) from
    /// bit 28 and drive B's (1 and 2 its directions, 0 both high) from bit 30.
    pub const LOG: u32 = 0xb2_0cc0;
    pub const LOG_COUNT: u32 = 0x00;
    pub const LOG_LAST: u32 = 0x04;
    pub const LOG_FIRST: u32 = 0x08;
    pub const LOG_ENTRY_BYTES: u32 = 8;
    pub const LOG_COMMAND_A_SHIFT: u32 = 28;
    pub const LOG_COMMAND_B_SHIFT: u32 = 30;
    pub const LOG_TICK_MASK: u32 = (1 << LOG_COMMAND_A_SHIFT) - 1;
    pub const LOG_ENTRIES: u32 = 63;
    pub const LOG_BYTES: u32 = LOG_FIRST + LOG_ENTRY_BYTES * LOG_ENTRIES;
    const _: () = assert!(LOG + LOG_BYTES <= BASE);

    /// Set by core 0 before the first of its idle stores (`replacement/witness/idle-park.S`), so that a fault in one does not
    /// repeat them.
    pub const IDLE_MARKER: u32 = 0xb2_0cbc;
    /// The flash charger's words end at 0xb20c40.
    const _: () = assert!(IDLE_MARKER + 4 <= LOG && IDLE_MARKER >= 0xb2_0c40);
}

/// Owned domain-A task lifecycle counters (K7b) in the fixed bank, written through the uncached alias by the S3d
/// bodies and the timeout and delay callbacks with interrupts masked and the scheduler lock held, on core 0. Each call
/// that takes the lock increments one `COUNTS` word and stores `LAST`. `[BASE, BASE + WINDOW_BYTES)` is the USB
/// witness window.
pub mod lifecycle_progress {
    pub const BASE: u32 = 0xb2_0300;
    pub const ALIAS: u32 = 0x4000_0000;
    /// Staged with the owned services, followed by the image's build id; an image without them reads 0 here.
    pub const MAGIC: u32 = u32::from_le_bytes(*b"LCP1");
    pub const MAGIC_WORD: u32 = BASE;
    pub const BUILD: u32 = 0x04;
    /// The last call: its `COUNTS` index in bits 0..5, its task record's offset from the domain A task table in bits
    /// 5..18 (the slot is offset / 56 + 1), and the low 14 bits of its value from bit 18: the new priority for `+0x1c`,
    /// the expiry for `+0x4c`, the timeout for `+0x28`, the encoded id for `+0x18`, `+0x38` and `+0x3c`, the stored
    /// result for the callbacks.
    pub const LAST: u32 = 0x08;
    pub const LAST_TASK_SHIFT: u32 = 5;
    pub const LAST_VALUE_SHIFT: u32 = 18;
    /// The control variants' count of examined calls.
    pub const CONTROL: u32 = 0x0c;
    /// One wrapping word per (entry, outcome) pair, in `COUNTERS` order, then `OTHER`.
    pub const COUNTS: u32 = 0x10;
    pub const COUNTERS: [&str; 25] = [
        "terminate-refused", "terminate-terminated", "terminate-abandoned",
        "priority-refused", "priority-lost", "priority-running", "priority-ready", "priority-waiting", "priority-fifo",
        "priority-ordered", "priority-deferred",
        "timed-sleep-consumed", "timed-sleep-expired", "timed-sleep-armed",
        "release-refused", "release-released", "release-abandoned",
        "handler-release-refused", "handler-release-released", "handler-release-abandoned",
        "delay-armed", "timeout-object", "timeout-sleep", "timeout-abandoned", "delay-elapsed",
    ];
    /// The word after the named counters, for a pair no entry reports.
    pub const OTHER: u32 = COUNTERS.len() as u32;
    pub const WINDOW_BYTES: u32 = COUNTS + 4 * (OTHER + 1);
    pub const BYTES: u32 = WINDOW_BYTES;
    /// The journal table's spans (page offset, bytes), in copy order: `LAST` (the last K7b call before a stall, its
    /// task and value), then the counts.
    pub const JOURNAL_SPANS: [(u32, u32); 2] = [(LAST, 4), (COUNTS, 4 * (OTHER + 1))];
    const _: () = assert!(WINDOW_BYTES == 0x78 && OTHER < 1 << LAST_TASK_SHIFT && 120 * 56 < 1 << (LAST_VALUE_SHIFT - LAST_TASK_SHIFT));
    const _: () = assert!(BASE >= super::task_progress::BASE + super::task_progress::BYTES);
}

/// Owned domain-A dispatcher counters (K10) in the fixed bank, written through the uncached alias by the dispatch
/// route stubs on core 0 with IRQ masked. Each save, IRQ return, first entry, doorbell and null-selection route adds
/// one to its `COUNTS` word; the four switch routes also store `LAST`. `[BASE, BASE + WINDOW_BYTES)` is the USB
/// witness window.
pub mod dispatch_progress {
    pub const BASE: u32 = 0xb2_0a00;
    pub const ALIAS: u32 = 0x4000_0000;
    /// Staged with the owned dispatcher, followed by the image's build id; an image without it reads 0 here.
    pub const MAGIC: u32 = u32::from_le_bytes(*b"DSP1");
    pub const MAGIC_WORD: u32 = BASE;
    pub const BUILD: u32 = 0x04;
    /// The last switch: the left task's record address with bits 24..32 replaced by `LAST_*`.
    pub const LAST: u32 = 0x08;
    pub const LAST_SAVE: u32 = 1;
    pub const LAST_SAVE_DISCARD: u32 = 2;
    pub const LAST_IRQ: u32 = 3;
    pub const LAST_IRQ_DISCARD: u32 = 4;
    pub const LAST_REASON_SHIFT: u32 = 24;
    /// The control variants' count of examined calls.
    pub const CONTROL: u32 = 0x0c;
    /// One wrapping word per route, in `COUNTERS` order.
    pub const COUNTS: u32 = 0x10;
    pub const COUNTERS: [&str; 10] = [
        "save-switch", "save-discard", "irq-switch", "irq-discard", "irq-same", "irq-disabled", "doorbell",
        "first-entry", "null-selection", "null-lock-repair",
    ];
    pub const WINDOW_BYTES: u32 = COUNTS + 4 * COUNTERS.len() as u32;
    pub const BYTES: u32 = 0x100;
    /// The journal table's one span (page offset, bytes): the last switch before a stall.
    pub const JOURNAL_SPANS: [(u32, u32); 1] = [(LAST, 4)];
    const _: () = assert!(WINDOW_BYTES == 0x38 && WINDOW_BYTES <= BYTES);
    const _: () = assert!(BASE >= super::journal_rows::TABLE_END);
}

/// The owned vectors (KD4c): the slot switches, and the last stage each loader's interrupt entry and exit reached,
/// through the uncached alias. The words are in witness core 0's block, above the runtime-helper check's.
pub mod vector_progress {
    pub const ALIAS: u32 = 0x4000_0000;
    /// The step the journal's writer took last.
    pub const STEP: u32 = 0xb2_06d4;
    pub const SECONDARY_ARMED: u32 = 1;
    /// The switch is with a worker of core 1. `STAGES[1]` says whether it has run.
    pub const SECONDARY_ASKED: u32 = 2;
    pub const PRIMARY_SWITCHED: u32 = 3;
    /// No worker of core 1 took the switch.
    pub const SECONDARY_UNREACHED: u32 = 4;
    /// A's word, then B's. 0 until the loader's slots are switched.
    pub const STAGES: [u32; 2] = [0xb2_06d8, 0xb2_06dc];
    /// Core 0's interrupt returns into a Thumb IT block.
    pub const IT_RETURNS: u32 = 0xb2_06e0;
    pub const STAGE_MASK: u32 = 0xf;
    /// The nesting count, saturating at `DEPTH_MAX`.
    pub const DEPTH_SHIFT: u32 = 4;
    pub const DEPTH_MAX: u32 = 0xf;
    /// Set from the switch until the loader's first owned interrupt has ended.
    pub const FIRST: u32 = 1 << 8;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    #[repr(u32)]
    pub enum Stage {
        Entered = 1,
        /// The global lock holds this core's tag; the controller's enter follows.
        Claimed = 2,
        /// The handler returned, or there was none; the controller's leave follows.
        Returned = 3,
        /// Leave is done; the lock release and the nesting count follow.
        Exit = 4,
    }
    const _: () = assert!(STEP >= super::witness_progress::BASE + 0xd4 && STAGES[0] == STEP + 4 && STAGES[1] == STAGES[0] + 4);
    const _: () = assert!(IT_RETURNS == STAGES[1] + 4 && IT_RETURNS + 4 <= super::witness_progress::BASE + super::witness_progress::WINDOW_BYTES);
}

/// Owned interrupt-control calls (KD4), written through the uncached alias with IRQ masked; a disable relies on its
/// caller's mask.
pub mod interrupt_progress {
    pub const BASE: u32 = 0xb2_0f00;
    pub const ALIAS: u32 = 0x4000_0000;
    /// Staged with the owned entries; an image without them reads 0 here.
    pub const MAGIC: u32 = u32::from_le_bytes(*b"ICB1");
    pub const MAGIC_WORD: u32 = BASE;
    /// One block per loader, A's first, written by its entries.
    pub const BLOCKS: [u32; 2] = [BASE + 0x40, BASE + 0x80];
    pub const BLOCK_BYTES: u32 = 0x40;
    /// Block offsets.
    pub const ENTERS: u32 = 0x00;
    pub const LEAVES: u32 = 0x04;
    /// Enters that returned no handler.
    pub const UNHANDLED: u32 = 0x08;
    /// The last operation: its line in bits 0..8, and for an enter its priority in bits 8..12 and the nesting count in
    /// bits 12..16. The `Operation` starts at bit 16.
    pub const LAST: u32 = 0x0c;
    pub const LAST_PRIORITY_SHIFT: u32 = 8;
    pub const LAST_NESTING_SHIFT: u32 = 12;
    pub const LAST_OPERATION_SHIFT: u32 = 16;
    pub const RAISES: u32 = 0x10;
    pub const CLEARS: u32 = 0x14;
    pub const DEFINES: u32 = 0x18;
    pub const DISABLES: u32 = 0x1c;
    /// Every active-line word a nested enter's scan read, or-ed.
    pub const NESTED_ACTIVE: u32 = 0x20;
    /// The control variants' count of examined calls.
    pub const CONTROL: u32 = 0x24;
    pub const BYTES: u32 = 0xc0;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    #[repr(u32)]
    pub enum Operation {
        Enter = 1,
        Leave = 2,
        Raise = 3,
        ClearPending = 4,
        Define = 5,
        Disable = 6,
    }
    const _: () = assert!(CONTROL < BLOCK_BYTES && BLOCKS[1] + BLOCK_BYTES == BASE + BYTES);
}

/// Owned domain-A scheduler-core counters (K9) in the fixed bank, written through the uncached alias by the insert,
/// remove, reset, prepare, requeue and rotate bodies, which run with IRQ masked and the scheduler lock held, on core 0.
/// Each call increments one `COUNTS` word and stores `LAST`. `[BASE, BASE + WINDOW_BYTES)` is the USB witness window.
pub mod scheduler_progress {
    pub const BASE: u32 = 0xb2_0b00;
    pub const ALIAS: u32 = 0x4000_0000;
    /// Staged with the owned entries, followed by the image's build id; an image without them reads 0 here.
    pub const MAGIC: u32 = u32::from_le_bytes(*b"SCP1");
    pub const MAGIC_WORD: u32 = BASE;
    pub const BUILD: u32 = 0x04;
    /// The last call: its `COUNTS` index in bits 0..5, its task record's offset from the domain A task table in bits
    /// 5..18 (the slot is offset / 56 + 1), and from bit 18 the task's priority after the call (rotate: its argument,
    /// requeue: the new priority). A rotate of an empty list names the list head, whose offset is not a slot's and
    /// can reach the value bits.
    pub const LAST: u32 = 0x08;
    pub const LAST_TASK_SHIFT: u32 = 5;
    pub const LAST_VALUE_SHIFT: u32 = 18;
    /// The control variants' count of examined calls.
    pub const CONTROL: u32 = 0x0c;
    /// One wrapping word per outcome, in `COUNTERS` order, then `OTHER`.
    pub const COUNTS: u32 = 0x10;
    pub const COUNTERS: [&str; 15] = [
        "insert-kept", "insert-selected", "insert-lost", "insert-demoted",
        "remove-kept", "remove-next", "remove-found", "remove-idle",
        "reset", "prepare-kept", "prepare-selected", "requeue",
        "rotate-short", "rotate-kept", "rotate-selected",
    ];
    /// The word after the named counters, for an outcome no entry reports.
    pub const OTHER: u32 = COUNTERS.len() as u32;
    pub const WINDOW_BYTES: u32 = COUNTS + 4 * (OTHER + 1);
    pub const BYTES: u32 = 0x100;
    /// The journal table's one span (page offset, bytes): the last list change before a stall, its task and priority.
    pub const JOURNAL_SPANS: [(u32, u32); 1] = [(LAST, 4)];
    const _: () = assert!(WINDOW_BYTES == 0x50 && OTHER < 1 << LAST_TASK_SHIFT && 120 * 56 <= 1 << (LAST_VALUE_SHIFT - LAST_TASK_SHIFT));
    const _: () = assert!(WINDOW_BYTES <= 248 && WINDOW_BYTES <= BYTES);
    const _: () = assert!(BASE >= super::dispatch_progress::BASE + super::dispatch_progress::BYTES);
}

/// Domain B's counter pages, each laid out as domain A's page of the same name, between K8's bodies and the witness's bank.
pub mod domain_b_progress {
    pub const BASE: u32 = 0xb2_4600;
    pub const HELPER: u32 = BASE + 0x000;
    /// `task_progress` with the last note in `GATE`'s first word (`LAST_*` below) and no gate-task rows.
    pub const TASK: u32 = BASE + 0x200;
    pub const LIFECYCLE: u32 = BASE + 0x300;
    /// Per executing core: domain B's creates and deletes run on both cores under no lock.
    pub const TASK_RECORD: [u32; 2] = [BASE + 0x400, BASE + 0x440];
    pub const CYCLIC: [u32; 2] = [BASE + 0x500, BASE + 0x600];
    /// Per executing core, `queue_progress::DIVERGENT_CREATES`' tally for domain B's pool creates.
    pub const POOL_CREATE: [u32; 2] = [BASE + 0x480, BASE + 0x484];
    pub const SCHEDULER: u32 = BASE + 0x700;
    pub const DISPATCH: u32 = BASE + 0x800;
    pub const INTERRUPT: u32 = BASE + 0x900;
    pub const END: u32 = BASE + 0xa00;
    const _: () = assert!(END <= super::witness_progress::BANK);

    /// The task part of a `LAST` word: bits 2..20 of the record's address, from bit `shift`. Bit 19 is set for a domain
    /// B task and clear for a domain A one.
    #[inline(always)]
    pub const fn last_task(record: u32, shift: u32) -> u32 {
        (record << 12 >> 14) << shift
    }
    pub const LAST_TASK_BITS: u32 = 18;
    const _: () = assert!(super::lifecycle_progress::LAST_TASK_SHIFT == super::scheduler_progress::LAST_TASK_SHIFT);
    /// Where the value starts in `LIFECYCLE`'s and `SCHEDULER`'s `LAST`.
    pub const LAST_VALUE_SHIFT: u32 = super::scheduler_progress::LAST_TASK_SHIFT + LAST_TASK_BITS;

    /// `TASK`'s last note: its counter's page offset in words in bits 0..6, the `last_task` from bit 6, and its outcome
    /// from `LAST_OUTCOME_SHIFT`.
    pub const LAST_TASK_SHIFT: u32 = 6;
    pub const LAST_OUTCOME_SHIFT: u32 = LAST_TASK_SHIFT + LAST_TASK_BITS;
    const _: () = assert!(super::task_progress::WINDOW_BYTES / 4 <= 1 << LAST_TASK_SHIFT);
    const _: () = assert!(HELPER + super::helper_progress::BYTES <= TASK && TASK + super::task_progress::BYTES <= LIFECYCLE);
    const _: () = assert!(LIFECYCLE + super::lifecycle_progress::BYTES <= TASK_RECORD[0]);
    const _: () = assert!(TASK_RECORD[0] + super::task_record_progress::BYTES <= TASK_RECORD[1]);
    const _: () = assert!(TASK_RECORD[1] + super::task_record_progress::BYTES <= POOL_CREATE[0]);
    const _: () = assert!(CYCLIC[0] + super::cyclic_progress::BYTES <= CYCLIC[1] && CYCLIC[1] + super::cyclic_progress::BYTES <= SCHEDULER);
    const _: () = assert!(SCHEDULER + super::scheduler_progress::BYTES <= DISPATCH && DISPATCH + super::dispatch_progress::BYTES <= INTERRUPT);
    const _: () = assert!(INTERRUPT + super::interrupt_progress::BYTES <= END);
}

/// Core 1's MPU region samples (the Core1Regions passenger on loader A's `+0x1618` core-1 path), in domain B's timer
/// arena `[0x40a5aa00,0x40a5b200)` above its 184 eight-byte nodes, written by core 1 alone through the uncached alias,
/// the region registers read with IRQ masked. `[FIRST, SETTLED)` is reserved and stays zero. The settled record is
/// taken once image 4's saved plain window length has read 0 for `SETTLE_TICKS` ticks and again `REPEAT_TICKS` after
/// that, each time overwriting the record.
/// A record's done word is 0 while it is written, and is written after its CRC, which core 1 folds one word per later
/// call.
pub mod core1_regions {
    pub const BASE: u32 = 0xa5_afc0;
    pub const ALIAS: u32 = 0x4000_0000;
    pub const FIRST: u32 = 0x00;
    pub const SETTLED: u32 = 0x80;
    pub const RECORD_BYTES: u32 = 0x80;
    /// Record offsets. `[DONE, SAMPLED)` is what the journal copies: the done word, tick cell `TICK_CELL` at the
    /// sample, the CP14 c2 identity, and the CRC32 of the 27 sampled words as little-endian bytes: the done word, then
    /// `[SAMPLED, CPSR)`.
    pub const DONE: u32 = 0x00;
    pub const TICK: u32 = 0x04;
    pub const IDENTITY: u32 = 0x08;
    pub const CRC: u32 = 0x0c;
    /// RGNR at the sample, the MPUIR word (written 0), then DRBAR, DRSR and DRACR of regions 0 to 7.
    pub const SAMPLED: u32 = 0x10;
    pub const RGNR: u32 = SAMPLED;
    pub const MPUIR: u32 = 0x14;
    pub const REGIONS: u32 = 0x18;
    pub const REGION_COUNT: u32 = 8;
    pub const REGION_BYTES: u32 = 12;
    pub const SAMPLED_WORDS: u32 = 27;
    /// CPSR at the passenger's entry, and RGNR read back after its restore.
    pub const CPSR: u32 = 0x78;
    pub const RGNR_RESTORED: u32 = 0x7c;
    /// The settled record's done word for its first sample; "C1R3" and "C1R4" for the two repeats.
    pub const SETTLED_MAGIC: u32 = u32::from_le_bytes(*b"C1R2");
    pub const SETTLED_SAMPLES: u32 = 3;
    /// One more than the tick at which core 1 first read the saved window as settled; 0 before.
    pub const SEEN: u32 = 0x100;
    /// The tick of the first settled sample, from which `REPEAT_TICKS` count.
    pub const ANCHOR: u32 = 0x104;
    /// One row per settled sample: its tick and CRC.
    pub const LOG: u32 = 0x108;
    pub const LOG_ROW_BYTES: u32 = 8;
    /// The tick from which a core-1 call runs the checks; earlier calls only compare it with the tick cell. 0 while a
    /// CRC is in progress.
    pub const DUE: u32 = LOG + LOG_ROW_BYTES * SETTLED_SAMPLES;
    /// While a CRC is in progress: the done value it will publish, the CRC register, and the record offset of the next
    /// input word (0 when idle). The first input word is the done value, held in the record's `CRC` word.
    pub const PENDING: u32 = DUE + 4;
    pub const CRC_STATE: u32 = PENDING + 4;
    pub const CRC_POS: u32 = CRC_STATE + 4;
    pub const BYTES: u32 = CRC_POS + 4;
    pub const SETTLE_TICKS: u32 = 2;
    pub const REPEAT_TICKS: [u32; 2] = [256, 1024];
    /// `DUE` ahead of a call that sampled nothing.
    pub const POLL_TICKS: u32 = 16;
    /// `DUE` ahead of the last settled sample.
    pub const DONE_TICKS: u32 = 0x4000_0000;
    /// Image 4's saved plain window (base, length), written by the flashloader worker 0x73bc54 at 0x73bddc..
    pub const SAVED_WINDOW: u32 = 0x40a6_c7e0;
    /// Domain B's handler-context word; 0 in task context.
    pub const HANDLER_CONTEXT_B: u32 = 0x400e_4564;
    pub const TICK_CELL: u32 = 0x400c_0800;
    const _: () = assert!(REGIONS + REGION_COUNT * REGION_BYTES == CPSR && 4 + (CPSR - SAMPLED) == 4 * SAMPLED_WORDS);
    const _: () = assert!(SETTLED == FIRST + RECORD_BYTES);
    const _: () = assert!(SEEN >= SETTLED + RECORD_BYTES && RGNR_RESTORED < RECORD_BYTES && ANCHOR == SEEN + 4 && LOG == ANCHOR + 4);
    const _: () = assert!(BASE >= 0xa5_aa00 + 184 * 8 && BASE + BYTES <= 0xa5_b200);
}

#[cfg(test)]
mod tests {
    use super::domain_b_progress::last_task;

    #[test]
    fn a_domain_b_last_word_names_a_task_of_either_domain() {
        assert_eq!(last_task(0x400e_fecc + 87 * 56, 5) >> 5 << 2, 0xe_fecc + 87 * 56);
        assert_eq!(last_task(0x4005_ff0c + 27 * 56, 5) >> 5 << 2, 0x5_ff0c + 27 * 56);
    }
}
