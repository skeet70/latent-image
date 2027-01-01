use core::mem::{offset_of, size_of};
use core::ptr::{addr_of, read_volatile, with_exposed_provenance};
use core::sync::atomic::{fence, AtomicU32, Ordering::{Relaxed, Release}};

use super::{CleanupStatus, InitStatus, RetainedStatus, RootMode, TokenOutput};

const TICK: u32 = 0x400c_0800;

#[repr(u32)]
pub(super) enum Phase {
    Entered = 1,
    CheckingInitA = 2,
    InitARefused = 3,
    CheckingInitB = 4,
    InitBRefused = 5,
    ModeInFlight = 6,
    ModeReturned = 7,
    LaterInFlight = 8,
    LaterHandback = 9,
    RegistrationInFlight = 10,
    RegistrationReturned = 11,
    CleanupRequested = 12,
    CleanupReturned = 13,
}

#[repr(C)]
struct Sample {
    raw: AtomicU32,
    inverse: AtomicU32,
}

impl Sample {
    const ABSENT: Self = Self { raw: AtomicU32::new(0), inverse: AtomicU32::new(0) };

    #[inline(always)]
    fn write(&self, raw: u32) {
        self.raw.store(raw, Relaxed);
        self.inverse.store(!raw, Relaxed);
    }
}

#[repr(C, align(32))]
struct Receipt {
    schema: u32,
    intent: AtomicU32,
    init_refusal: Sample,
    mode: Sample,
    registration_status: Sample,
    registration_token: Sample,
    cleanup_status: Sample,
    ticks: [Sample; 8],
    reserved: [u32; 3],
    committed: AtomicU32,
}

const _: () = assert!(size_of::<Receipt>() == 128 && offset_of!(Receipt, committed) == 124);

#[no_mangle]
#[link_section = ".data.root_boundary"]
static XM1_ROOT_BOUNDARY: Receipt = Receipt {
    schema: 0x3242_5452,
    intent: AtomicU32::new(0),
    init_refusal: Sample::ABSENT,
    mode: Sample::ABSENT,
    registration_status: Sample::ABSENT,
    registration_token: Sample::ABSENT,
    cleanup_status: Sample::ABSENT,
    ticks: [Sample::ABSENT; 8],
    reserved: [0; 3],
    committed: AtomicU32::new(0),
};

#[inline(always)]
fn receipt() -> &'static Receipt {
    let address = addr_of!(XM1_ROOT_BOUNDARY).expose_provenance() | 0x4000_0000;
    // SAFETY: the bank maps the aligned, file-backed receipt at this uncached alias.
    unsafe { &*with_exposed_provenance::<Receipt>(address) }
}

impl Receipt {
    #[inline(always)]
    fn publish(&self, phase: Phase, payload: impl FnOnce(&Self)) {
        let sequence = phase as u32;
        self.intent.store(sequence, Relaxed);
        fence(Release);
        if let Some(tick) = self.ticks.get(sequence.wrapping_sub(Phase::ModeInFlight as u32) as usize) {
            // SAFETY: loader A publishes this aligned tick before dispatching Root104.
            tick.write(unsafe { read_volatile(TICK as *const u32) });
        }
        payload(self);
        self.committed.store(sequence, Release);
    }
}

#[inline(never)]
pub(super) fn phase(next: Phase) {
    receipt().publish(next, |_| {});
}

#[inline(never)]
pub(super) fn init_refused(next: Phase, status: InitStatus) {
    receipt().publish(next, |r| r.init_refusal.write(status.0));
}

#[inline(never)]
pub(super) fn mode(mode: RootMode) -> RootMode {
    receipt().publish(Phase::ModeReturned, |r| r.mode.write(mode.0));
    mode
}

#[inline(never)]
pub(super) fn registration(status: RetainedStatus, token: TokenOutput) {
    receipt().publish(Phase::RegistrationReturned, |r| {
        r.registration_status.write(status.0);
        // SAFETY: the retained registration takes the stock aligned token output word.
        r.registration_token.write(unsafe { read_volatile(token.0 as *const u32) });
    });
}

#[inline(never)]
pub(super) fn cleanup(status: CleanupStatus) -> CleanupStatus {
    receipt().publish(Phase::CleanupReturned, |r| r.cleanup_status.write(status.0 as u32));
    status
}
