//! `TIMER_SAMPLER2_RECORD`, shared by the payload and the host decoder: little-endian 32-bit
//! words in field order, no padding.

pub const MAGIC: u32 = u32::from_le_bytes(*b"TSM2");
pub const LAYOUT: u32 = 3;

pub const STATE_IDLE: u32 = 0;
pub const STATE_RUNNING: u32 = 1;
pub const STATE_COMPLETE: u32 = 2;
/// The dispatcher's CPSR mode field read User; nothing past it ran.
pub const STATE_UNPRIVILEGED: u32 = 3;

pub const PASSES: usize = 8;
/// Instructions in one unrolled block of the dependent, mixed and load classes.
pub const BLOCK: u32 = 64;
pub const LOAD_BUFFER_WORDS: usize = 64;

pub const CLASS_TIGHT: u32 = 0;
pub const CLASS_DEPENDENT_ADD: u32 = 1;
pub const CLASS_INDEPENDENT_MIX: u32 = 2;
pub const CLASS_WARM_LOADS: u32 = 3;
pub const CLASSES: [u32; 4] = [CLASS_TIGHT, CLASS_DEPENDENT_ADD, CLASS_INDEPENDENT_MIX, CLASS_WARM_LOADS];
pub const KS: [u32; 2] = [64, 1024];
pub const VARIANTS: usize = CLASSES.len() * KS.len();

/// Pass 0 runs with the peer core free, pass 1 after the park request.
pub const PEER_FREE: usize = 0;
pub const PEER_PARK_REQUESTED: usize = 1;

/// CNTENS bits for the cycle counter and event counters 0, 1 and 2.
pub const PMU_COUNTERS: u32 = (1 << 31) | 7;
/// PMNC bits 3 (D), 2 (C) and 1 (P).
pub const PMNC_DIVIDER: u32 = 1 << 3;
pub const PMNC_RESETS: u32 = 6;
pub const EVENTS: [u32; 3] = [EVENT_INSTRUCTIONS, EVENT_EXCEPTIONS, EVENT_DUAL_ISSUED];
pub const EVENT_INSTRUCTIONS: u32 = 0x08;
pub const EVENT_EXCEPTIONS: u32 = 0x09;
pub const EVENT_DUAL_ISSUED: u32 = 0x5e;
pub const PMU_SKIPPED: u32 = 0;
pub const PMU_USED: u32 = 1;

/// Peer bits in `Span::peer_before`/`peer_after`.
pub const PEER_PARKED: u32 = 1;
pub const PEER_EXITED: u32 = 2;

pub const PEER_EXIT_NONE: u32 = 0;
pub const PEER_EXIT_RELEASED: u32 = 1;
pub const PEER_EXIT_BOUND: u32 = 2;
pub const PEER_EXIT_UNPRIVILEGED: u32 = 3;
/// The job ran after core 0 had already written the release.
pub const PEER_EXIT_LATE: u32 = 4;
/// The job ran on the dispatcher's own core.
pub const PEER_EXIT_SAME_CORE: u32 = 5;

/// Kernel timer counts core 1 may stay parked, inside one 30,000-count tick.
pub const PEER_TIMER_BOUND: u32 = 20_000;
/// Backstop iterations of one uncached load and one timer read each, should the timer stall.
pub const PEER_SPIN_BOUND: u32 = 0x80000;
/// Iterations of one uncached load each for core 0's waits.
pub const WAIT_BOUND: u32 = 0x40000;
pub const PARK_NONCE: u32 = 0x5453_0002;

pub const PAIRS: usize = 3;
pub const PAIR_SITES: [(u32, u32); PAIRS] = [
    (0x00ff_7c54, 0x0074_6834),
    (0x00f5_3a50, 0x00f5_3850),
    (0x00f5_3498, 0x00ee_99f0),
];
pub const INTERVALS: usize = 8;
pub const OPEN_LIMIT: u32 = 64;
pub const NO_PAIR: u32 = u32::MAX;
pub const CORE0_IDENTITY: u32 = 0x4003;

pub const VOID_NONE: u32 = 0;
pub const VOID_EXCEPTIONS: u32 = 1;
pub const VOID_TICK_CROSSED: u32 = 2;
pub const VOID_COUNTER_RANGE: u32 = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Span {
    pub masked_cpsr: u32,
    pub start: u32,
    pub end: u32,
    pub cycles: u32,
    pub instructions: u32,
    pub exceptions: u32,
    pub dual_issued: u32,
    pub peer_before: u32,
    pub peer_after: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Variant {
    pub class: u32,
    pub k: u32,
    pub spans: [Span; PASSES],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Pass {
    pub peer: u32,
    pub variants: [Variant; VARIANTS],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Placement {
    pub code: u32,
    pub record: u32,
    pub load_buffer: u32,
    pub stack: u32,
}

/// The PMU registers a masked window saves and puts back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct SavedPmu {
    pub pmnc: u32,
    pub cntens: u32,
    pub flag: u32,
    pub pmselr: u32,
    pub intens: u32,
    pub ccnt: u32,
    pub types: [u32; 3],
    pub counts: [u32; 3],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Pmu {
    pub state: u32,
    pub pmnc_saved: u32,
    pub pmnc_restored: u32,
    pub cntens_saved: u32,
    pub cntens_restored: u32,
    pub pmselr_saved: u32,
    pub pmselr_restored: u32,
    pub flag_saved: u32,
    pub intens_saved: u32,
    pub intens_restored: u32,
    /// Spans whose PMNC, CNTENS, PMSELR or INTENS read back differently after restore.
    pub restore_mismatches: u32,
}

/// Signal words are written by one core and read by the other through the uncached alias.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Park {
    pub nonce: u32,
    pub post_status: u32,
    pub wait_spins: u32,
    pub parked: u32,
    pub release_wait_spins: u32,
    pub parked_word: u32,
    pub release_word: u32,
    pub exit_word: u32,
    pub completion_word: u32,
    pub completion_result: u32,
    pub peer_identity: u32,
    pub peer_entry_cpsr: u32,
    pub peer_masked_cpsr: u32,
    pub peer_spins: u32,
    pub peer_exit: u32,
    /// Kernel timer counts the peer saw while parked.
    pub peer_timer_counts: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Interval {
    pub a_cpsr: u32,
    pub a_lr: u32,
    pub timer_a: u32,
    pub timer_b: u32,
    pub cycles: u32,
    pub instructions: u32,
    pub exceptions: u32,
    pub dual_issued: u32,
    pub void: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct PairLog {
    pub a_site: u32,
    pub b_site: u32,
    pub opened: u32,
    pub valid: u32,
    pub void: u32,
    pub restore_mismatches: u32,
    pub intervals: [Interval; INTERVALS],
}

/// The PMU state saved at A and the counters read at A, for the one interval a core may hold open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Open {
    pub pair: u32,
    pub a_cpsr: u32,
    pub a_lr: u32,
    pub timer_a: u32,
    pub saved: SavedPmu,
    pub start_cycles: u32,
    pub start_instructions: u32,
    pub start_exceptions: u32,
    pub start_dual_issued: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct CoreCpi {
    pub identity: u32,
    pub busy_skips: u32,
    pub open: Open,
    pub pairs: [PairLog; PAIRS],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Record {
    pub magic: u32,
    pub layout: u32,
    pub state: u32,
    pub handler_calls: u32,
    pub entry_cpsr: u32,
    pub core_identity: u32,
    /// Pair-hook entries whose CPSR mode field read User.
    pub cpi_user_skips: u32,
    pub placement: Placement,
    pub pmu: Pmu,
    pub park: Park,
    pub passes: [Pass; 2],
    /// Index 0 is core identity `0x4003`, index 1 any other.
    pub cpi: [CoreCpi; 2],
}

pub const RECORD_BYTES: usize = core::mem::size_of::<Record>();

const ZERO_SPAN: Span = Span {
    masked_cpsr: 0, start: 0, end: 0, cycles: 0, instructions: 0, exceptions: 0, dual_issued: 0, peer_before: 0, peer_after: 0,
};
const ZERO_INTERVAL: Interval = Interval {
    a_cpsr: 0, a_lr: 0, timer_a: 0, timer_b: 0, cycles: 0, instructions: 0, exceptions: 0, dual_issued: 0, void: 0,
};
const CLOSED: Open = Open {
    pair: NO_PAIR, a_cpsr: 0, a_lr: 0, timer_a: 0,
    saved: SavedPmu { pmnc: 0, cntens: 0, flag: 0, pmselr: 0, intens: 0, ccnt: 0, types: [0; 3], counts: [0; 3] },
    start_cycles: 0, start_instructions: 0, start_exceptions: 0, start_dual_issued: 0,
};

const fn pass(peer: usize) -> Pass {
    let mut variants = [Variant { class: 0, k: 0, spans: [ZERO_SPAN; PASSES] }; VARIANTS];
    let mut index = 0;
    while index < VARIANTS {
        variants[index].class = CLASSES[index / KS.len()];
        variants[index].k = KS[index % KS.len()];
        index += 1;
    }
    Pass { peer: peer as u32, variants }
}

const fn core_cpi() -> CoreCpi {
    let mut pairs = [PairLog { a_site: 0, b_site: 0, opened: 0, valid: 0, void: 0, restore_mismatches: 0, intervals: [ZERO_INTERVAL; INTERVALS] }; PAIRS];
    let mut index = 0;
    while index < PAIRS {
        pairs[index].a_site = PAIR_SITES[index].0;
        pairs[index].b_site = PAIR_SITES[index].1;
        index += 1;
    }
    CoreCpi { identity: 0, busy_skips: 0, open: CLOSED, pairs }
}

impl Record {
    pub const INITIAL: Record = Record {
        magic: MAGIC,
        layout: LAYOUT,
        state: STATE_IDLE,
        handler_calls: 0,
        entry_cpsr: 0,
        core_identity: 0,
        cpi_user_skips: 0,
        placement: Placement { code: 0, record: 0, load_buffer: 0, stack: 0 },
        pmu: Pmu {
            state: PMU_SKIPPED, pmnc_saved: 0, pmnc_restored: 0, cntens_saved: 0, cntens_restored: 0,
            pmselr_saved: 0, pmselr_restored: 0, flag_saved: 0, intens_saved: 0, intens_restored: 0, restore_mismatches: 0,
        },
        park: Park {
            nonce: 0, post_status: 0, wait_spins: 0, parked: 0, release_wait_spins: 0, parked_word: 0, release_word: 0,
            exit_word: 0, completion_word: 0, completion_result: 0, peer_identity: 0, peer_entry_cpsr: 0,
            peer_masked_cpsr: 0, peer_spins: 0, peer_exit: PEER_EXIT_NONE, peer_timer_counts: 0,
        },
        passes: [pass(PEER_FREE), pass(PEER_PARK_REQUESTED)],
        cpi: [core_cpi(), core_cpi()],
    };
}

/// The count argument a class body takes for `k` instructions of that class.
pub const fn body_count(class: u32, k: u32) -> u32 {
    if class == CLASS_TIGHT { k } else { k / BLOCK }
}

/// Instructions one body call executes for `k`, from `classes.S`: the tight loop is SUBS and
/// BNE per iteration; the other classes add SUBS and BNE per block, and the dependent and mixed
/// classes one setup MOV. The call and BX LR are excluded.
pub const fn body_instructions(class: u32, k: u32) -> u32 {
    match class {
        CLASS_TIGHT => 2 * k,
        CLASS_DEPENDENT_ADD | CLASS_INDEPENDENT_MIX => 1 + (BLOCK + 2) * (k / BLOCK),
        _ => (BLOCK + 2) * (k / BLOCK),
    }
}
