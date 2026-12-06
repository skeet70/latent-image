//! Timer sampler (reports/emulator-device-fidelity-audit.md section 4.1, parts C and D, and
//! reports/timer-sampler.md). On the first call through the stock dispatcher `0x00bfb028`, in a
//! privileged mode only, it reads the core's identity registers, samples the kernel timer and
//! times fixed instruction classes against it into `TIMER_SAMPLER_RECORD`. It writes nothing
//! outside its allocation; the CSSELR and PMU registers it changes are restored before IRQ is
//! unmasked again.
#![no_std]

#[allow(dead_code)]
mod record;

use core::arch::asm;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};
use record::*;

const TIMER: *const u32 = 0xfff9_1000 as *const u32;
const TIMER_RELOAD: *const u32 = 0xfff9_1004 as *const u32;
const UNCACHED: usize = 0x4000_0000;
const MODE_MASK: u32 = 0x1f;
const MODE_USER: u32 = 0x10;
const IRQ_MASKED: u32 = 1 << 7;

#[no_mangle]
pub static mut TIMER_SAMPLER_RECORD: Record = Record::INITIAL;

type Body = unsafe extern "C" fn(u32, *const u32);

extern "C" {
    fn timer_sampler_tight(count: u32, buffer: *const u32);
    fn timer_sampler_dependent_add(count: u32, buffer: *const u32);
    fn timer_sampler_independent_mix(count: u32, buffer: *const u32);
    fn timer_sampler_warm_loads(count: u32, buffer: *const u32);
}

macro_rules! put {
    ($place:expr, $value:expr) => {
        write_volatile(addr_of_mut!($place), $value)
    };
}

#[inline(always)]
fn cpsr() -> u32 {
    let value: u32;
    unsafe { asm!("mrs {0}, cpsr", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

/// Masks IRQ and returns the CPSR read back after masking.
#[inline(always)]
unsafe fn mask() -> u32 {
    asm!("cpsid i", options(nostack, preserves_flags));
    cpsr()
}

#[inline(always)]
unsafe fn unmask(entry: u32) {
    if entry & IRQ_MASKED == 0 {
        asm!("cpsie i", options(nostack, preserves_flags));
    }
}

macro_rules! mrc {
    ($coprocessor:literal, $opc1:literal, $crn:literal, $crm:literal, $opc2:literal) => {{
        let value: u32;
        asm!(concat!("mrc ", $coprocessor, ", ", $opc1, ", {0}, ", $crn, ", ", $crm, ", ", $opc2),
            out(reg) value, options(nostack, preserves_flags));
        value
    }};
}

macro_rules! mcr {
    ($opc1:literal, $crn:literal, $crm:literal, $opc2:literal, $value:expr) => {
        asm!(concat!("mcr p15, ", $opc1, ", {0}, ", $crn, ", ", $crm, ", ", $opc2, "\n isb"),
            in(reg) $value, options(nostack, preserves_flags))
    };
}

unsafe fn read_identity(record: *mut Record, entry: u32) {
    let identity = addr_of_mut!((*record).identity);
    put!((*record).core_identity, mrc!("p14", 0, "c2", "c0", 0));
    put!((*identity).midr, mrc!("p15", 0, "c0", "c0", 0));
    put!((*identity).mpidr, mrc!("p15", 0, "c0", "c0", 5));
    put!((*identity).mpuir, mrc!("p15", 0, "c0", "c0", 4));
    put!((*identity).sctlr, mrc!("p15", 0, "c1", "c0", 0));
    put!((*identity).actlr, mrc!("p15", 0, "c1", "c0", 1));
    put!((*identity).clidr, mrc!("p15", 1, "c0", "c0", 1));
    put!((*identity).btcm_region, mrc!("p15", 0, "c9", "c1", 0));
    put!((*identity).atcm_region, mrc!("p15", 0, "c9", "c1", 1));
    put!((*identity).masked_cpsr, mask());
    let saved = mrc!("p15", 2, "c0", "c0", 0);
    mcr!(2, "c0", "c0", 0, 0u32);
    let data = mrc!("p15", 1, "c0", "c0", 0);
    mcr!(2, "c0", "c0", 0, 1u32);
    let instruction = mrc!("p15", 1, "c0", "c0", 0);
    mcr!(2, "c0", "c0", 0, saved);
    let restored = mrc!("p15", 2, "c0", "c0", 0);
    unmask(entry);
    put!((*identity).csselr_saved, saved);
    put!((*identity).ccsidr_data, data);
    put!((*identity).ccsidr_instruction, instruction);
    put!((*identity).csselr_restored, restored);
}

#[derive(Clone, Copy)]
struct PmuState {
    pmnc: u32,
    cntens: u32,
    flag: u32,
    pmselr: u32,
    cycles: u32,
    types: [u32; 2],
    counts: [u32; 2],
}

#[derive(Clone, Copy, Default)]
struct Counters {
    cycles: u32,
    instructions: u32,
    dual_issued: u32,
}

unsafe fn select(counter: u32) {
    mcr!(0, "c9", "c12", 5, counter);
}

unsafe fn pmu_save() -> PmuState {
    let mut state = PmuState {
        pmnc: mrc!("p15", 0, "c9", "c12", 0),
        cntens: mrc!("p15", 0, "c9", "c12", 1),
        flag: mrc!("p15", 0, "c9", "c12", 3),
        pmselr: mrc!("p15", 0, "c9", "c12", 5),
        cycles: mrc!("p15", 0, "c9", "c13", 0),
        types: [0; 2],
        counts: [0; 2],
    };
    for counter in 0..2 {
        select(counter);
        state.types[counter as usize] = mrc!("p15", 0, "c9", "c13", 1);
        state.counts[counter as usize] = mrc!("p15", 0, "c9", "c13", 2);
    }
    state
}

unsafe fn pmu_program(saved: &PmuState) {
    select(0);
    mcr!(0, "c9", "c13", 1, EVENT_INSTRUCTIONS);
    select(1);
    mcr!(0, "c9", "c13", 1, EVENT_DUAL_ISSUED);
    mcr!(0, "c9", "c12", 2, saved.cntens & !PMU_COUNTERS);
    mcr!(0, "c9", "c12", 1, PMU_COUNTERS);
    mcr!(0, "c9", "c12", 0, (saved.pmnc | 1) & !(PMNC_DIVIDER | PMNC_RESETS));
}

unsafe fn pmu_read() -> Counters {
    let cycles = mrc!("p15", 0, "c9", "c13", 0);
    select(0);
    let instructions = mrc!("p15", 0, "c9", "c13", 2);
    select(1);
    let dual_issued = mrc!("p15", 0, "c9", "c13", 2);
    Counters { cycles, instructions, dual_issued }
}

/// Puts back what `pmu_program` and the counting changed; returns PMNC, CNTENS and PMSELR read back.
unsafe fn pmu_restore(saved: &PmuState) -> [u32; 3] {
    mcr!(0, "c9", "c12", 2, PMU_COUNTERS & !saved.cntens);
    mcr!(0, "c9", "c12", 0, saved.pmnc & !PMNC_RESETS);
    mcr!(0, "c9", "c12", 1, saved.cntens & !PMU_COUNTERS);
    for counter in 0..2 {
        select(counter);
        mcr!(0, "c9", "c13", 1, saved.types[counter as usize]);
        mcr!(0, "c9", "c13", 2, saved.counts[counter as usize]);
    }
    mcr!(0, "c9", "c13", 0, saved.cycles);
    let raised = mrc!("p15", 0, "c9", "c12", 3) & !saved.flag & PMU_COUNTERS;
    mcr!(0, "c9", "c12", 3, raised);
    select(saved.pmselr);
    [mrc!("p15", 0, "c9", "c12", 0), mrc!("p15", 0, "c9", "c12", 1), mrc!("p15", 0, "c9", "c12", 5)]
}

/// One masked span: counter reads around one body call, with the PMU programmed inside the mask.
unsafe fn span(record: *mut Record, entry: u32, body: Body, count: u32, buffer: *const u32) -> Span {
    let masked = mask();
    let saved = pmu_save();
    pmu_program(&saved);
    let before = pmu_read();
    let start = read_volatile(TIMER);
    body(count, buffer);
    let end = read_volatile(TIMER);
    let after = pmu_read();
    let restored = pmu_restore(&saved);
    unmask(entry);
    let pmu = addr_of_mut!((*record).pmu);
    if read_volatile(addr_of!((*pmu).state)) == PMU_SKIPPED {
        put!((*pmu).state, PMU_USED);
        put!((*pmu).pmnc_saved, saved.pmnc);
        put!((*pmu).cntens_saved, saved.cntens);
        put!((*pmu).pmselr_saved, saved.pmselr);
        put!((*pmu).flag_saved, saved.flag);
    }
    put!((*pmu).pmnc_restored, restored[0]);
    put!((*pmu).cntens_restored, restored[1]);
    put!((*pmu).pmselr_restored, restored[2]);
    if restored[0] != saved.pmnc & !PMNC_RESETS || restored[1] != saved.cntens || restored[2] != saved.pmselr {
        put!((*pmu).restore_mismatches, read_volatile(addr_of!((*pmu).restore_mismatches)).wrapping_add(1));
    }
    Span {
        masked_cpsr: masked,
        start,
        end,
        cycles: after.cycles.wrapping_sub(before.cycles),
        instructions: after.instructions.wrapping_sub(before.instructions),
        dual_issued: after.dual_issued.wrapping_sub(before.dual_issued),
    }
}

fn body(class: u32) -> Body {
    match class {
        CLASS_TIGHT => timer_sampler_tight,
        CLASS_DEPENDENT_ADD => timer_sampler_dependent_add,
        CLASS_INDEPENDENT_MIX => timer_sampler_independent_mix,
        _ => timer_sampler_warm_loads,
    }
}

#[no_mangle]
pub extern "C" fn timer_sampler_on_dispatch(_registers: *mut u32) {
    let record = (addr_of_mut!(TIMER_SAMPLER_RECORD) as usize | UNCACHED) as *mut Record;
    unsafe {
        put!((*record).handler_calls, read_volatile(addr_of!((*record).handler_calls)).wrapping_add(1));
        if read_volatile(addr_of!((*record).state)) != STATE_IDLE {
            return;
        }
        let entry = cpsr();
        put!((*record).entry_cpsr, entry);
        if entry & MODE_MASK == MODE_USER {
            put!((*record).state, STATE_UNPRIVILEGED);
            return;
        }
        put!((*record).state, STATE_RUNNING);
        let stack: u32;
        asm!("mov {0}, sp", out(reg) stack, options(nomem, nostack, preserves_flags));
        let samples = addr_of!(TIMER_SAMPLER_RECORD.samples) as *const u32;
        put!((*record).placement, Placement {
            code: timer_sampler_on_dispatch as *const () as u32,
            record: addr_of!(TIMER_SAMPLER_RECORD) as u32,
            samples: samples as u32,
            load_buffer: samples as u32,
            stack,
        });
        read_identity(record, entry);

        put!((*record).sampler_masked_cpsr, mask());
        put!((*record).reload, read_volatile(TIMER_RELOAD));
        let mut index = 0;
        while index < SAMPLES {
            put!((*record).samples[index], read_volatile(TIMER));
            index += 1;
        }
        unmask(entry);

        let mut variant = 0;
        while variant < VARIANTS {
            let class = read_volatile(addr_of!((*record).variants[variant].class));
            let count = body_count(class, read_volatile(addr_of!((*record).variants[variant].k)));
            span(record, entry, body(class), count, samples);
            let mut pass = 0;
            while pass < PASSES {
                let measured = span(record, entry, body(class), count, samples);
                put!((*record).variants[variant].spans[pass], measured);
                pass += 1;
            }
            variant += 1;
        }
        put!((*record).state, STATE_COMPLETE);
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}
