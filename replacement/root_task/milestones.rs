use core::arch::naked_asm;
use core::mem::{offset_of, size_of};
use core::ptr::{addr_of, read_volatile, with_exposed_provenance};
use core::sync::atomic::{AtomicU32, Ordering::{Relaxed, Release}};

use super::{root_periodic_callback, CleanupStatus, InitStatus, ResourceId, RetainedStatus, TokenOutput};

const TICK: u32 = 0x400c_0800;
const UNCACHED: usize = 0x4000_0000;

#[repr(u32)]
pub(super) enum Phase {
    Entered = 1,
    CreatingResources = 2,
    ResourceLoopReturned = 3,
    CheckingInitA = 4,
    InitARefused = 5,
    CheckingInitB = 6,
    InitBRefused = 7,
    AlternateStartup = 8,
    Registering = 9,
    RegistrationReturned = 10,
    CleanupRequested = 11,
    CleanupReturned = 12,
}

#[repr(C, align(32))]
struct Receipt {
    phase: AtomicU32,
    version: u32,
    entered_tick: AtomicU32,
    phase_tick: AtomicU32,
    resource_returns: AtomicU32,
    resource_failures: AtomicU32,
    first_failed_resource: AtomicU32,
    first_resource_status: AtomicU32,
    init_a_status: AtomicU32,
    init_b_status: AtomicU32,
    registration_status: AtomicU32,
    registration_token: AtomicU32,
    cleanup_status: AtomicU32,
    reserved: u32,
    callback_seen: AtomicU32,
    callback_tick: AtomicU32,
}

const _: () = assert!(size_of::<Receipt>() == 64);

#[no_mangle]
#[link_section = ".data.root_milestones"]
static XM1_ROOT_MILESTONES: Receipt = Receipt {
    phase: AtomicU32::new(0),
    version: 1,
    entered_tick: AtomicU32::new(0),
    phase_tick: AtomicU32::new(0),
    resource_returns: AtomicU32::new(0),
    resource_failures: AtomicU32::new(0),
    first_failed_resource: AtomicU32::new(0),
    first_resource_status: AtomicU32::new(0),
    init_a_status: AtomicU32::new(0),
    init_b_status: AtomicU32::new(0),
    registration_status: AtomicU32::new(0),
    registration_token: AtomicU32::new(0),
    cleanup_status: AtomicU32::new(0),
    reserved: 0,
    callback_seen: AtomicU32::new(0),
    callback_tick: AtomicU32::new(0),
};

fn receipt() -> &'static Receipt {
    let address = addr_of!(XM1_ROOT_MILESTONES).expose_provenance() | UNCACHED;
    // SAFETY: the staged bank owns the aligned receipt in both DRAM views.
    unsafe { &*with_exposed_provenance::<Receipt>(address) }
}

fn tick() -> u32 {
    // SAFETY: loader A publishes the aligned tick before dispatching Root104.
    unsafe { read_volatile(TICK as *const u32) }
}

#[inline(never)]
pub(super) fn enter() {
    let r = receipt();
    let now = tick();
    r.entered_tick.store(now, Relaxed);
    r.phase_tick.store(now, Relaxed);
    r.phase.store(Phase::Entered as u32, Release);
}

#[inline(never)]
pub(super) fn phase(phase: Phase) {
    let r = receipt();
    r.phase_tick.store(tick(), Relaxed);
    r.phase.store(phase as u32, Release);
}

#[inline(never)]
pub(super) fn resource(id: ResourceId, status: RetainedStatus) {
    // Only Root104 publishes the task fields, in resource order.
    let r = receipt();
    if status.0 != 0 {
        let failures = r.resource_failures.load(Relaxed);
        if failures == 0 {
            r.first_failed_resource.store(id.0, Relaxed);
            r.first_resource_status.store(status.0, Relaxed);
        }
        r.resource_failures.store(failures + 1, Relaxed);
    }
    r.resource_returns.store(id.0, Release);
}

#[inline(never)]
pub(super) fn init_a(status: InitStatus) {
    receipt().init_a_status.store(status.0, Relaxed);
}

#[inline(never)]
pub(super) fn init_b(status: InitStatus) {
    receipt().init_b_status.store(status.0, Relaxed);
}

#[inline(never)]
pub(super) fn registration(status: RetainedStatus, token: TokenOutput) {
    let r = receipt();
    // SAFETY: Root104 calls this with the stock global token output word.
    r.registration_token.store(unsafe { read_volatile(token.0 as *const u32) }, Relaxed);
    r.registration_status.store(status.0, Relaxed);
    phase(Phase::RegistrationReturned);
}

#[inline(never)]
pub(super) fn cleanup(status: CleanupStatus) -> CleanupStatus {
    receipt().cleanup_status.store(status.0 as u32, Relaxed);
    phase(Phase::CleanupReturned);
    status
}

#[unsafe(naked)]
#[no_mangle]
pub(super) unsafe extern "C" fn xm1_root_callback_witness() {
    naked_asm!(
        "ldr r12, ={record} + 0x40000000",
        "ldr r1, [r12, #{seen}]",
        "cmp r1, #0",
        "bne 2f",
        "ldr r2, ={clock}",
        "ldr r1, [r2]",
        "str r1, [r12, #{tick}]",
        "mov r1, #1",
        "dmb ish",
        "str r1, [r12, #{seen}]",
        "2: b {stock}",
        record = sym XM1_ROOT_MILESTONES,
        seen = const offset_of!(Receipt, callback_seen),
        tick = const offset_of!(Receipt, callback_tick),
        clock = const TICK,
        stock = sym root_periodic_callback,
    );
}
