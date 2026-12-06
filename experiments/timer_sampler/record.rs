//! `TIMER_SAMPLER_RECORD`, shared by the payload and the host decoder: little-endian
//! 32-bit words in field order, no padding.

pub const MAGIC: u32 = u32::from_le_bytes(*b"TSMP");
pub const LAYOUT: u32 = 1;

pub const STATE_IDLE: u32 = 0;
pub const STATE_RUNNING: u32 = 1;
pub const STATE_COMPLETE: u32 = 2;
/// The dispatcher ran in User mode; nothing past the entry CPSR was read.
pub const STATE_UNPRIVILEGED: u32 = 3;

/// The payload runs from a hook on the stock dispatcher with the peer core running stock code.
pub const PEER_NOT_PARKED: u32 = 1;

pub const SAMPLES: usize = 4096;
pub const PASSES: usize = 8;
/// Instructions in one unrolled block of the dependent, mixed and load classes.
pub const BLOCK: u32 = 64;

pub const CLASS_TIGHT: u32 = 0;
pub const CLASS_DEPENDENT_ADD: u32 = 1;
pub const CLASS_INDEPENDENT_MIX: u32 = 2;
pub const CLASS_WARM_LOADS: u32 = 3;
pub const CLASSES: [u32; 4] = [CLASS_TIGHT, CLASS_DEPENDENT_ADD, CLASS_INDEPENDENT_MIX, CLASS_WARM_LOADS];
pub const KS: [u32; 2] = [64, 1024];
pub const VARIANTS: usize = CLASSES.len() * KS.len();

pub const PMU_SKIPPED: u32 = 0;
pub const PMU_USED: u32 = 1;
/// PMNC bits 3 (D), 2 (C) and 1 (P).
pub const PMNC_DIVIDER: u32 = 1 << 3;
pub const PMNC_RESETS: u32 = 6;
/// CNTENS bits for the cycle counter and event counters 0 and 1.
pub const PMU_COUNTERS: u32 = (1 << 31) | 3;
pub const EVENT_INSTRUCTIONS: u32 = 0x08;
pub const EVENT_DUAL_ISSUED: u32 = 0x5e;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Span {
    pub masked_cpsr: u32,
    pub start: u32,
    pub end: u32,
    pub cycles: u32,
    pub instructions: u32,
    pub dual_issued: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Variant {
    pub class: u32,
    pub k: u32,
    pub spans: [Span; PASSES],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Placement {
    pub code: u32,
    pub record: u32,
    pub samples: u32,
    pub load_buffer: u32,
    pub stack: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Identity {
    pub midr: u32,
    pub mpidr: u32,
    pub mpuir: u32,
    pub sctlr: u32,
    pub actlr: u32,
    pub clidr: u32,
    pub ccsidr_data: u32,
    pub ccsidr_instruction: u32,
    pub csselr_saved: u32,
    pub csselr_restored: u32,
    pub btcm_region: u32,
    pub atcm_region: u32,
    /// CPSR after masking for the CSSELR window.
    pub masked_cpsr: u32,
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
    /// Spans whose PMNC, CNTENS or PMSELR read back differently after restore.
    pub restore_mismatches: u32,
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
    pub peer: u32,
    pub placement: Placement,
    pub identity: Identity,
    pub pmu: Pmu,
    /// `0xfff91004`, read once before the samples.
    pub reload: u32,
    pub sampler_masked_cpsr: u32,
    pub variants: [Variant; VARIANTS],
    /// `0xfff91000`, read back to back with IRQ masked.
    pub samples: [u32; SAMPLES],
}

pub const RECORD_BYTES: usize = core::mem::size_of::<Record>();

impl Record {
    pub const INITIAL: Record = {
        let mut variants = [Variant { class: 0, k: 0, spans: [Span { masked_cpsr: 0, start: 0, end: 0, cycles: 0, instructions: 0, dual_issued: 0 }; PASSES] }; VARIANTS];
        let mut index = 0;
        while index < VARIANTS {
            variants[index].class = CLASSES[index / KS.len()];
            variants[index].k = KS[index % KS.len()];
            index += 1;
        }
        Record {
            magic: MAGIC,
            layout: LAYOUT,
            state: STATE_IDLE,
            handler_calls: 0,
            entry_cpsr: 0,
            core_identity: 0,
            peer: PEER_NOT_PARKED,
            placement: Placement { code: 0, record: 0, samples: 0, load_buffer: 0, stack: 0 },
            identity: Identity {
                midr: 0, mpidr: 0, mpuir: 0, sctlr: 0, actlr: 0, clidr: 0, ccsidr_data: 0, ccsidr_instruction: 0,
                csselr_saved: 0, csselr_restored: 0, btcm_region: 0, atcm_region: 0, masked_cpsr: 0,
            },
            pmu: Pmu {
                state: PMU_SKIPPED, pmnc_saved: 0, pmnc_restored: 0, cntens_saved: 0, cntens_restored: 0,
                pmselr_saved: 0, pmselr_restored: 0, flag_saved: 0, restore_mismatches: 0,
            },
            reload: 0,
            sampler_masked_cpsr: 0,
            variants,
            samples: [0; SAMPLES],
        }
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
