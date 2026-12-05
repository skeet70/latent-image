//! Timer sampler revision 2 (reports/timer-sampler-2.md). The stock dispatcher hook runs the TS1
//! instruction classes twice on its core, first with the peer free and then with the peer parked
//! in a channel-0x58 worker job. Hooks at the A and B sites of three stock pairs count cycles,
//! instructions, exceptions and dual-issued pairs from A's entry to the next B entry on the same
//! core. Every handler returns at once when its CPSR mode field reads User; every PMU register it
//! changes is restored at the end of the masked window or at B.
#![no_std]

#[allow(dead_code)]
mod record;

use core::arch::asm;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};
use record::*;

const TIMER: *const u32 = 0xfff9_1000 as *const u32;
const TIMER_PERIOD: u32 = 30_000;
const UNCACHED: usize = 0x4000_0000;
const MODE_MASK: u32 = 0x1f;
const MODE_USER: u32 = 0x10;
const IRQ_MASKED: u32 = 1 << 7;
const WORKER_POST: usize = 0x0072_503c;
const WORKER_CHANNEL: u32 = 0x58;
const WORKER_COMMAND: u16 = 0x6800;
const WORKER_PHASE: u32 = 6;
const WORKER_ORIGIN: u32 = 0x24;
/// Register words the trampoline saves: r0-r12, then the caller's lr.
const SAVED_LR: usize = 13;

#[no_mangle]
pub static mut TIMER_SAMPLER2_RECORD: Record = Record::INITIAL;

#[no_mangle]
pub static LOAD_BUFFER: [u32; LOAD_BUFFER_WORDS] = [0x5a5a_5a5a; LOAD_BUFFER_WORDS];

type Body = unsafe extern "C" fn(u32, *const u32);

extern "C" {
    fn timer_sampler_tight(count: u32, buffer: *const u32);
    fn timer_sampler_dependent_add(count: u32, buffer: *const u32);
    fn timer_sampler_independent_mix(count: u32, buffer: *const u32);
    fn timer_sampler_warm_loads(count: u32, buffer: *const u32);
}

/// The installer's `worker_inner` layout (menu/ram_push_installer.c).
#[repr(C)]
pub struct WorkerInner {
    origin: u32,
    phase: u32,
    action: extern "C" fn(u32, u32) -> i32,
    argument: u32,
    length: u32,
    completion: extern "C" fn(u32, u32, i32),
    cookie: u32,
}

/// The installer's packed `worker_outer` layout.
#[repr(C, packed)]
pub struct WorkerOuter {
    command: u16,
    source: u8,
    destination: u8,
    length: u32,
    inner: &'static WorkerInner,
}

#[no_mangle]
pub static PARK_JOB: WorkerInner = WorkerInner {
    origin: WORKER_ORIGIN,
    phase: WORKER_PHASE,
    action: park_action,
    argument: 0,
    length: 0,
    completion: park_complete,
    cookie: 0,
};

#[no_mangle]
pub static PARK_REQUEST: WorkerOuter = WorkerOuter {
    command: WORKER_COMMAND,
    source: WORKER_ORIGIN as u8,
    destination: WORKER_CHANNEL as u8,
    length: core::mem::size_of::<WorkerInner>() as u32,
    inner: &PARK_JOB,
};

/// Record fields are copied a word at a time through volatile accesses, which keeps struct
/// copies out of `memcpy`.
macro_rules! put {
    ($place:expr, $value:expr) => {
        store(addr_of_mut!($place), $value)
    };
}

macro_rules! get {
    ($place:expr) => {
        load(addr_of!($place))
    };
}

#[inline(always)]
unsafe fn store<T: Copy>(destination: *mut T, value: T) {
    let source = addr_of!(value) as *const u32;
    let target = destination as *mut u32;
    let mut word = 0;
    while word < core::mem::size_of::<T>() / 4 {
        write_volatile(target.add(word), read_volatile(source.add(word)));
        word += 1;
    }
}

#[inline(always)]
unsafe fn load<T: Copy>(source: *const T) -> T {
    let mut value = core::mem::MaybeUninit::<T>::uninit();
    let target = value.as_mut_ptr() as *mut u32;
    let words = source as *const u32;
    let mut word = 0;
    while word < core::mem::size_of::<T>() / 4 {
        write_volatile(target.add(word), read_volatile(words.add(word)));
        word += 1;
    }
    value.assume_init()
}

fn record() -> *mut Record {
    (addr_of_mut!(TIMER_SAMPLER2_RECORD) as usize | UNCACHED) as *mut Record
}

#[inline(always)]
fn cpsr() -> u32 {
    let value: u32;
    unsafe { asm!("mrs {0}, cpsr", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

#[inline(always)]
fn privileged(status: u32) -> bool {
    status & MODE_MASK != MODE_USER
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

unsafe fn core_identity() -> u32 {
    mrc!("p14", 0, "c2", "c0", 0)
}

#[derive(Clone, Copy)]
struct PmuState {
    pmnc: u32,
    cntens: u32,
    flag: u32,
    pmselr: u32,
    cycles: u32,
    types: [u32; 3],
    counts: [u32; 3],
}

#[derive(Clone, Copy, Default)]
struct Counters {
    cycles: u32,
    instructions: u32,
    exceptions: u32,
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
        types: [0; 3],
        counts: [0; 3],
    };
    for counter in 0..3 {
        select(counter);
        state.types[counter as usize] = mrc!("p15", 0, "c9", "c13", 1);
        state.counts[counter as usize] = mrc!("p15", 0, "c9", "c13", 2);
    }
    state
}

unsafe fn pmu_program(saved: &PmuState) {
    for counter in 0..3 {
        select(counter);
        mcr!(0, "c9", "c13", 1, EVENTS[counter as usize]);
    }
    mcr!(0, "c9", "c12", 2, saved.cntens & !PMU_COUNTERS);
    mcr!(0, "c9", "c12", 1, PMU_COUNTERS);
    mcr!(0, "c9", "c12", 0, (saved.pmnc | 1) & !(PMNC_DIVIDER | PMNC_RESETS));
}

unsafe fn pmu_read() -> Counters {
    let cycles = mrc!("p15", 0, "c9", "c13", 0);
    select(0);
    let instructions = mrc!("p15", 0, "c9", "c13", 2);
    select(1);
    let exceptions = mrc!("p15", 0, "c9", "c13", 2);
    select(2);
    let dual_issued = mrc!("p15", 0, "c9", "c13", 2);
    Counters { cycles, instructions, exceptions, dual_issued }
}

/// Puts back what `pmu_program` and the counting changed; returns PMNC, CNTENS and PMSELR read back.
unsafe fn pmu_restore(saved: &PmuState) -> [u32; 3] {
    mcr!(0, "c9", "c12", 2, PMU_COUNTERS & !saved.cntens);
    mcr!(0, "c9", "c12", 0, saved.pmnc & !PMNC_RESETS);
    mcr!(0, "c9", "c12", 1, saved.cntens & !PMU_COUNTERS);
    for counter in 0..3 {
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

fn restored_as_saved(restored: [u32; 3], saved: &PmuState) -> bool {
    restored[0] == saved.pmnc & !PMNC_RESETS && restored[1] == saved.cntens && restored[2] == saved.pmselr
}

unsafe fn peer_bits(record: *mut Record) -> u32 {
    let nonce = get!((*record).park.nonce);
    u32::from(get!((*record).park.parked_word) == nonce) * PEER_PARKED
        | u32::from(get!((*record).park.exit_word) == nonce) * PEER_EXITED
}

/// One masked span: counter reads around one body call, with the PMU programmed inside the mask.
unsafe fn span(record: *mut Record, entry: u32, body: Body, count: u32) -> Span {
    let peer_before = peer_bits(record);
    let masked = mask();
    let saved = pmu_save();
    pmu_program(&saved);
    let before = pmu_read();
    let start = read_volatile(TIMER);
    body(count, LOAD_BUFFER.as_ptr());
    let end = read_volatile(TIMER);
    let after = pmu_read();
    let restored = pmu_restore(&saved);
    unmask(entry);
    let pmu = addr_of_mut!((*record).pmu);
    if get!((*pmu).state) == PMU_SKIPPED {
        put!((*pmu).state, PMU_USED);
        put!((*pmu).pmnc_saved, saved.pmnc);
        put!((*pmu).cntens_saved, saved.cntens);
        put!((*pmu).pmselr_saved, saved.pmselr);
        put!((*pmu).flag_saved, saved.flag);
    }
    put!((*pmu).pmnc_restored, restored[0]);
    put!((*pmu).cntens_restored, restored[1]);
    put!((*pmu).pmselr_restored, restored[2]);
    if !restored_as_saved(restored, &saved) {
        put!((*pmu).restore_mismatches, get!((*pmu).restore_mismatches).wrapping_add(1));
    }
    Span {
        masked_cpsr: masked,
        start,
        end,
        cycles: after.cycles.wrapping_sub(before.cycles),
        instructions: after.instructions.wrapping_sub(before.instructions),
        exceptions: after.exceptions.wrapping_sub(before.exceptions),
        dual_issued: after.dual_issued.wrapping_sub(before.dual_issued),
        peer_before,
        peer_after: peer_bits(record),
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

unsafe fn run_pass(record: *mut Record, entry: u32, pass: usize) {
    let mut variant = 0;
    while variant < VARIANTS {
        let class = get!((*record).passes[pass].variants[variant].class);
        let count = body_count(class, get!((*record).passes[pass].variants[variant].k));
        span(record, entry, body(class), count);
        let mut index = 0;
        while index < PASSES {
            let measured = span(record, entry, body(class), count);
            put!((*record).passes[pass].variants[variant].spans[index], measured);
            index += 1;
        }
        variant += 1;
    }
}

/// Runs on the peer core in the channel-0x58 worker: parks IRQ-masked until core 0 releases it
/// or `PEER_SPIN_BOUND` loads have passed.
extern "C" fn park_action(_argument: u32, _length: u32) -> i32 {
    let record = record();
    unsafe {
        let entry = cpsr();
        put!((*record).park.peer_entry_cpsr, entry);
        if !privileged(entry) {
            put!((*record).park.peer_exit, PEER_EXIT_UNPRIVILEGED);
            return 0;
        }
        let nonce = get!((*record).park.nonce);
        put!((*record).park.peer_identity, core_identity());
        if get!((*record).park.release_word) == nonce {
            put!((*record).park.peer_exit, PEER_EXIT_LATE);
            put!((*record).park.exit_word, nonce);
            return 0;
        }
        put!((*record).park.peer_masked_cpsr, mask());
        put!((*record).park.parked_word, nonce);
        let mut spins = 0;
        let mut exit = PEER_EXIT_BOUND;
        while spins < PEER_SPIN_BOUND {
            if get!((*record).park.release_word) == nonce {
                exit = PEER_EXIT_RELEASED;
                break;
            }
            spins += 1;
        }
        put!((*record).park.peer_spins, spins);
        put!((*record).park.peer_exit, exit);
        put!((*record).park.exit_word, nonce);
        unmask(entry);
    }
    0
}

extern "C" fn park_complete(_cookie: u32, _origin: u32, result: i32) {
    let record = record();
    unsafe {
        put!((*record).park.completion_result, result as u32);
        put!((*record).park.completion_word, get!((*record).park.nonce));
    }
}

/// Posts the park job and waits for the peer's PARKED; returns whether it parked.
unsafe fn park(record: *mut Record) -> bool {
    put!((*record).park.release_word, 0);
    put!((*record).park.parked_word, 0);
    put!((*record).park.exit_word, 0);
    put!((*record).park.nonce, PARK_NONCE);
    let post: extern "C" fn(u32, *const WorkerOuter) -> i32 = core::mem::transmute(WORKER_POST);
    let status = post(WORKER_CHANNEL, &PARK_REQUEST);
    put!((*record).park.post_status, status as u32);
    if status != 0 {
        return false;
    }
    let mut spins = 0;
    while spins < WAIT_BOUND && get!((*record).park.parked_word) != PARK_NONCE {
        spins += 1;
    }
    put!((*record).park.wait_spins, spins);
    let parked = get!((*record).park.parked_word) == PARK_NONCE;
    put!((*record).park.parked, u32::from(parked));
    parked
}

unsafe fn release(record: *mut Record) {
    put!((*record).park.release_word, PARK_NONCE);
    let mut spins = 0;
    while spins < WAIT_BOUND && get!((*record).park.exit_word) != PARK_NONCE {
        spins += 1;
    }
    put!((*record).park.release_wait_spins, spins);
}

#[no_mangle]
pub extern "C" fn timer_sampler2_on_dispatch(_registers: *mut u32) {
    let record = record();
    unsafe {
        put!((*record).handler_calls, get!((*record).handler_calls).wrapping_add(1));
        if get!((*record).state) != STATE_IDLE {
            return;
        }
        let entry = cpsr();
        put!((*record).entry_cpsr, entry);
        if !privileged(entry) {
            put!((*record).state, STATE_UNPRIVILEGED);
            return;
        }
        put!((*record).state, STATE_RUNNING);
        let stack: u32;
        asm!("mov {0}, sp", out(reg) stack, options(nomem, nostack, preserves_flags));
        put!((*record).placement, Placement {
            code: timer_sampler2_on_dispatch as *const () as u32,
            record: addr_of!(TIMER_SAMPLER2_RECORD) as u32,
            load_buffer: LOAD_BUFFER.as_ptr() as u32,
            stack,
        });
        put!((*record).core_identity, core_identity());
        run_pass(record, entry, PEER_FREE);
        park(record);
        run_pass(record, entry, PEER_PARK_REQUESTED);
        release(record);
        put!((*record).state, STATE_COMPLETE);
    }
}

unsafe fn core_slot(record: *mut Record) -> *mut CoreCpi {
    let identity = core_identity();
    let slot = addr_of_mut!((*record).cpi[usize::from(identity != CORE0_IDENTITY)]);
    put!((*slot).identity, identity);
    slot
}

unsafe fn cpi_open<const PAIR: usize>(registers: *const u32) {
    let pair = PAIR;
    let record = record();
    let entry = cpsr();
    if !privileged(entry) {
        put!((*record).cpi_user_skips, get!((*record).cpi_user_skips).wrapping_add(1));
        return;
    }
    let slot = core_slot(record);
    let log = addr_of_mut!((*slot).pairs[pair]);
    if get!((*slot).open.pair) != NO_PAIR {
        put!((*slot).busy_skips, get!((*slot).busy_skips).wrapping_add(1));
        return;
    }
    if get!((*log).valid) as usize >= INTERVALS || get!((*log).opened) >= OPEN_LIMIT {
        return;
    }
    put!((*log).opened, get!((*log).opened) + 1);
    let lr = read_volatile(registers.add(SAVED_LR));
    mask();
    let saved = pmu_save();
    pmu_program(&saved);
    let timer_a = read_volatile(TIMER);
    let start = pmu_read();
    put!((*slot).open, Open {
        pair: pair as u32,
        a_cpsr: entry,
        a_lr: lr,
        timer_a,
        pmnc: saved.pmnc,
        cntens: saved.cntens,
        flag: saved.flag,
        pmselr: saved.pmselr,
        ccnt: saved.cycles,
        types: saved.types,
        counts: saved.counts,
        start_cycles: start.cycles,
        start_instructions: start.instructions,
        start_exceptions: start.exceptions,
        start_dual_issued: start.dual_issued,
    });
    unmask(entry);
}

unsafe fn cpi_close<const PAIR: usize>() {
    let pair = PAIR;
    let record = record();
    let entry = cpsr();
    if !privileged(entry) {
        put!((*record).cpi_user_skips, get!((*record).cpi_user_skips).wrapping_add(1));
        return;
    }
    let slot = core_slot(record);
    if get!((*slot).open.pair) != pair as u32 {
        return;
    }
    mask();
    let end = pmu_read();
    let timer_b = read_volatile(TIMER);
    let open: Open = get!((*slot).open);
    let saved = PmuState {
        pmnc: open.pmnc, cntens: open.cntens, flag: open.flag, pmselr: open.pmselr, cycles: open.ccnt,
        types: open.types, counts: open.counts,
    };
    let restored = pmu_restore(&saved);
    put!((*slot).open.pair, NO_PAIR);
    unmask(entry);
    let log = addr_of_mut!((*slot).pairs[pair]);
    if !restored_as_saved(restored, &saved) {
        put!((*log).restore_mismatches, get!((*log).restore_mismatches).wrapping_add(1));
    }
    let exceptions = end.exceptions.wrapping_sub(open.start_exceptions);
    let void = if exceptions != 0 {
        VOID_EXCEPTIONS
    } else if open.timer_a >= TIMER_PERIOD || timer_b >= TIMER_PERIOD {
        VOID_COUNTER_RANGE
    } else if timer_b < open.timer_a {
        VOID_TICK_CROSSED
    } else {
        VOID_NONE
    };
    let valid = get!((*log).valid);
    if valid as usize >= INTERVALS {
        return;
    }
    put!((*log).intervals[valid as usize], Interval {
        a_cpsr: open.a_cpsr,
        a_lr: open.a_lr,
        timer_a: open.timer_a,
        timer_b,
        cycles: end.cycles.wrapping_sub(open.start_cycles),
        instructions: end.instructions.wrapping_sub(open.start_instructions),
        exceptions,
        dual_issued: end.dual_issued.wrapping_sub(open.start_dual_issued),
        void,
    });
    if void == VOID_NONE {
        put!((*log).valid, valid + 1);
    } else {
        put!((*log).void, get!((*log).void).wrapping_add(1));
    }
}

#[no_mangle]
pub extern "C" fn timer_sampler2_a0(registers: *mut u32) {
    unsafe { cpi_open::<0>(registers) }
}

#[no_mangle]
pub extern "C" fn timer_sampler2_b0(_registers: *mut u32) {
    unsafe { cpi_close::<0>() }
}

#[no_mangle]
pub extern "C" fn timer_sampler2_a1(registers: *mut u32) {
    unsafe { cpi_open::<1>(registers) }
}

#[no_mangle]
pub extern "C" fn timer_sampler2_b1(_registers: *mut u32) {
    unsafe { cpi_close::<1>() }
}

#[no_mangle]
pub extern "C" fn timer_sampler2_a2(registers: *mut u32) {
    unsafe { cpi_open::<2>(registers) }
}

#[no_mangle]
pub extern "C" fn timer_sampler2_b2(_registers: *mut u32) {
    unsafe { cpi_close::<2>() }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}
