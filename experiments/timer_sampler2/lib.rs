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

unsafe fn pmu_save(saved: *mut SavedPmu) {
    put!((*saved).pmnc, mrc!("p15", 0, "c9", "c12", 0));
    put!((*saved).cntens, mrc!("p15", 0, "c9", "c12", 1));
    put!((*saved).flag, mrc!("p15", 0, "c9", "c12", 3));
    put!((*saved).pmselr, mrc!("p15", 0, "c9", "c12", 5));
    put!((*saved).intens, mrc!("p15", 0, "c9", "c14", 1));
    put!((*saved).ccnt, mrc!("p15", 0, "c9", "c13", 0));
    for counter in 0..3 {
        select(counter);
        put!((*saved).types[counter as usize], mrc!("p15", 0, "c9", "c13", 1));
        put!((*saved).counts[counter as usize], mrc!("p15", 0, "c9", "c13", 2));
    }
}

unsafe fn pmu_program(saved: *const SavedPmu) {
    mcr!(0, "c9", "c14", 2, PMU_COUNTERS);
    for counter in 0..3 {
        select(counter);
        mcr!(0, "c9", "c13", 1, EVENTS[counter as usize]);
    }
    mcr!(0, "c9", "c12", 2, get!((*saved).cntens) & !PMU_COUNTERS);
    mcr!(0, "c9", "c12", 1, PMU_COUNTERS);
    mcr!(0, "c9", "c12", 0, (get!((*saved).pmnc) | 1) & !(PMNC_DIVIDER | PMNC_RESETS));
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

/// Puts back what `pmu_program` and the counting changed; returns PMNC, CNTENS, PMSELR and
/// INTENS read back.
unsafe fn pmu_restore(saved: *const SavedPmu) -> [u32; 4] {
    let cntens = get!((*saved).cntens);
    mcr!(0, "c9", "c12", 2, PMU_COUNTERS & !cntens);
    mcr!(0, "c9", "c12", 0, get!((*saved).pmnc) & !PMNC_RESETS);
    mcr!(0, "c9", "c12", 1, cntens & !PMU_COUNTERS);
    for counter in 0..3 {
        select(counter);
        mcr!(0, "c9", "c13", 1, get!((*saved).types[counter as usize]));
        mcr!(0, "c9", "c13", 2, get!((*saved).counts[counter as usize]));
    }
    mcr!(0, "c9", "c13", 0, get!((*saved).ccnt));
    let raised = mrc!("p15", 0, "c9", "c12", 3) & !get!((*saved).flag) & PMU_COUNTERS;
    mcr!(0, "c9", "c12", 3, raised);
    mcr!(0, "c9", "c14", 1, get!((*saved).intens) & PMU_COUNTERS);
    select(get!((*saved).pmselr));
    [
        mrc!("p15", 0, "c9", "c12", 0),
        mrc!("p15", 0, "c9", "c12", 1),
        mrc!("p15", 0, "c9", "c12", 5),
        mrc!("p15", 0, "c9", "c14", 1),
    ]
}

unsafe fn restored_as_saved(restored: [u32; 4], saved: *const SavedPmu) -> bool {
    restored[0] == get!((*saved).pmnc) & !PMNC_RESETS
        && restored[1] == get!((*saved).cntens)
        && restored[2] == get!((*saved).pmselr)
        && restored[3] == get!((*saved).intens)
}

unsafe fn peer_bits(record: *mut Record) -> u32 {
    let nonce = get!((*record).park.nonce);
    u32::from(get!((*record).park.parked_word) == nonce) * PEER_PARKED
        | u32::from(get!((*record).park.exit_word) == nonce) * PEER_EXITED
}

/// One masked span: counter reads around one body call, with the PMU programmed inside the mask.
unsafe fn span(record: *mut Record, entry: u32, body: Body, count: u32) -> Span {
    let peer_before = peer_bits(record);
    let mut storage = core::mem::MaybeUninit::<SavedPmu>::uninit();
    let saved = storage.as_mut_ptr();
    let masked = mask();
    pmu_save(saved);
    pmu_program(saved);
    let before = pmu_read();
    let start = read_volatile(TIMER);
    body(count, LOAD_BUFFER.as_ptr());
    let end = read_volatile(TIMER);
    let after = pmu_read();
    let restored = pmu_restore(saved);
    unmask(entry);
    let pmu = addr_of_mut!((*record).pmu);
    if get!((*pmu).state) == PMU_SKIPPED {
        put!((*pmu).state, PMU_USED);
        put!((*pmu).pmnc_saved, get!((*saved).pmnc));
        put!((*pmu).cntens_saved, get!((*saved).cntens));
        put!((*pmu).pmselr_saved, get!((*saved).pmselr));
        put!((*pmu).flag_saved, get!((*saved).flag));
        put!((*pmu).intens_saved, get!((*saved).intens));
    }
    put!((*pmu).pmnc_restored, restored[0]);
    put!((*pmu).cntens_restored, restored[1]);
    put!((*pmu).pmselr_restored, restored[2]);
    put!((*pmu).intens_restored, restored[3]);
    if !restored_as_saved(restored, saved) {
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

/// Runs on the peer core in the channel-0x58 worker: parks IRQ-masked until core 0 releases it,
/// `PEER_TIMER_BOUND` kernel timer counts pass or `PEER_SPIN_BOUND` iterations pass.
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
        let identity = core_identity();
        put!((*record).park.peer_identity, identity);
        let early = if identity == get!((*record).core_identity) {
            PEER_EXIT_SAME_CORE
        } else if get!((*record).park.release_word) == nonce {
            PEER_EXIT_LATE
        } else {
            PEER_EXIT_NONE
        };
        if early != PEER_EXIT_NONE {
            put!((*record).park.peer_exit, early);
            put!((*record).park.exit_word, nonce);
            return 0;
        }
        put!((*record).park.peer_masked_cpsr, mask());
        put!((*record).park.parked_word, nonce);
        let mut spins = 0;
        let mut elapsed = 0;
        let mut last = read_volatile(TIMER);
        let mut exit = PEER_EXIT_BOUND;
        while spins < PEER_SPIN_BOUND {
            if get!((*record).park.release_word) == nonce {
                exit = PEER_EXIT_RELEASED;
                break;
            }
            let now = read_volatile(TIMER);
            elapsed += if now >= last { now - last } else { now.wrapping_add(TIMER_PERIOD).wrapping_sub(last) };
            last = now;
            if elapsed >= PEER_TIMER_BOUND {
                break;
            }
            spins += 1;
        }
        put!((*record).park.peer_spins, spins);
        put!((*record).park.peer_timer_counts, elapsed);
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

/// Posts the park job and waits for the peer's PARKED; returns whether the job was posted.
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
    put!((*record).park.parked, u32::from(get!((*record).park.parked_word) == PARK_NONCE));
    true
}

/// Writes the release; with a posted job, waits for the peer's exit word.
unsafe fn release(record: *mut Record, posted: bool) {
    put!((*record).park.release_word, PARK_NONCE);
    if !posted {
        return;
    }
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
        let posted = park(record);
        run_pass(record, entry, PEER_PARK_REQUESTED);
        release(record, posted);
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
    let record = record();
    let entry = cpsr();
    if !privileged(entry) {
        put!((*record).cpi_user_skips, get!((*record).cpi_user_skips).wrapping_add(1));
        return;
    }
    let lr = read_volatile(registers.add(SAVED_LR));
    mask();
    let slot = core_slot(record);
    let log = addr_of_mut!((*slot).pairs[PAIR]);
    if get!((*slot).open.pair) != NO_PAIR {
        put!((*slot).busy_skips, get!((*slot).busy_skips).wrapping_add(1));
    } else if (get!((*log).valid) as usize) < INTERVALS && get!((*log).opened) < OPEN_LIMIT {
        put!((*log).opened, get!((*log).opened) + 1);
        let open = addr_of_mut!((*slot).open);
        pmu_save(addr_of_mut!((*open).saved));
        pmu_program(addr_of!((*open).saved));
        put!((*open).a_cpsr, entry);
        put!((*open).a_lr, lr);
        put!((*open).timer_a, read_volatile(TIMER));
        let start = pmu_read();
        put!((*open).start_cycles, start.cycles);
        put!((*open).start_instructions, start.instructions);
        put!((*open).start_exceptions, start.exceptions);
        put!((*open).start_dual_issued, start.dual_issued);
        put!((*open).pair, PAIR as u32);
    }
    unmask(entry);
}

unsafe fn cpi_close<const PAIR: usize>() {
    let record = record();
    let entry = cpsr();
    if !privileged(entry) {
        put!((*record).cpi_user_skips, get!((*record).cpi_user_skips).wrapping_add(1));
        return;
    }
    mask();
    let slot = core_slot(record);
    if get!((*slot).open.pair) != PAIR as u32 {
        unmask(entry);
        return;
    }
    let end = pmu_read();
    let timer_b = read_volatile(TIMER);
    let open = addr_of_mut!((*slot).open);
    let restored = pmu_restore(addr_of!((*open).saved));
    let consistent = restored_as_saved(restored, addr_of!((*open).saved));
    let timer_a = get!((*open).timer_a);
    let exceptions = end.exceptions.wrapping_sub(get!((*open).start_exceptions));
    let log = addr_of_mut!((*slot).pairs[PAIR]);
    if !consistent {
        put!((*log).restore_mismatches, get!((*log).restore_mismatches).wrapping_add(1));
    }
    let void = if exceptions != 0 {
        VOID_EXCEPTIONS
    } else if timer_a >= TIMER_PERIOD || timer_b >= TIMER_PERIOD {
        VOID_COUNTER_RANGE
    } else if timer_b < timer_a {
        VOID_TICK_CROSSED
    } else {
        VOID_NONE
    };
    let valid = get!((*log).valid);
    if (valid as usize) < INTERVALS {
        let interval = addr_of_mut!((*log).intervals[valid as usize]);
        put!((*interval).a_cpsr, get!((*open).a_cpsr));
        put!((*interval).a_lr, get!((*open).a_lr));
        put!((*interval).timer_a, timer_a);
        put!((*interval).timer_b, timer_b);
        put!((*interval).cycles, end.cycles.wrapping_sub(get!((*open).start_cycles)));
        put!((*interval).instructions, end.instructions.wrapping_sub(get!((*open).start_instructions)));
        put!((*interval).exceptions, exceptions);
        put!((*interval).dual_issued, end.dual_issued.wrapping_sub(get!((*open).start_dual_issued)));
        put!((*interval).void, void);
        if void == VOID_NONE {
            put!((*log).valid, valid + 1);
        } else {
            put!((*log).void, get!((*log).void).wrapping_add(1));
        }
    }
    put!((*open).pair, NO_PAIR);
    unmask(entry);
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
