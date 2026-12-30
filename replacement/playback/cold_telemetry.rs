use core::ptr::{addr_of, read_volatile};
use core::sync::atomic::{fence, AtomicU32, Ordering};
use xm1_trace::{ClockProvenance, Config, Kind, PaintedStack};

const CORE0_TICK: *const u32 = 0x400c_0800 as *const u32;
const COLD_HEADER_BUILD_ID: *const u32 = 0x00ac_a410 as *const u32;

#[repr(u16)]
enum Site {
    RetainedCall = 0x0d00,
    JpegRegister = 0x0d01,
}

#[repr(transparent)]
struct Target(u32);
#[repr(transparent)]
struct Continuation(u32);
#[repr(transparent)]
struct ReturnedR0(u32);

#[repr(u32)]
enum ResetPhase {
    Returned = 0,
    ConfigureStatus = 1,
    ConfigureControl = 2,
    ReleaseStatus = 3,
    ReleaseControl = 4,
}

pub(super) enum ResetOrigin { Configure, Release }

#[repr(C, align(32))]
struct Pending(AtomicU32);

// Lock 9 owns the reset epoch and phase. The IRQ does not write this word.
#[unsafe(no_mangle)]
static XM1_JPEG_PENDING: Pending = Pending(AtomicU32::new(0));

fn pending() -> &'static AtomicU32 {
    let alias = (addr_of!(XM1_JPEG_PENDING) as usize) | 0x4000_0000;
    unsafe { &(*(alias as *const Pending)).0 }
}

pub(super) fn reset_begin(origin: ResetOrigin) {
    let word = pending();
    let epoch = word.load(Ordering::Relaxed).wrapping_add(16) & !0xf;
    let phase = match origin {
        ResetOrigin::Configure => ResetPhase::ConfigureStatus,
        ResetOrigin::Release => ResetPhase::ReleaseStatus,
    };
    word.store(epoch | phase as u32, Ordering::Release);
    fence(Ordering::SeqCst);
}

pub(super) fn reset_control() {
    let word = pending();
    let state = word.load(Ordering::Relaxed);
    let phase = if state & 0xf == ResetPhase::ConfigureStatus as u32 {
        ResetPhase::ConfigureControl
    } else {
        ResetPhase::ReleaseControl
    };
    word.store((state & !0xf) | phase as u32, Ordering::Release);
    fence(Ordering::SeqCst);
}

pub(super) fn reset_returned() {
    let word = pending();
    word.store((word.load(Ordering::Relaxed) & !0xf) | ResetPhase::Returned as u32, Ordering::Release);
}

#[unsafe(no_mangle)]
fn xm1_trace_config() -> Config<'static> {
    Config {
        build_id: unsafe { read_volatile(COLD_HEADER_BUILD_ID) },
        clock: ClockProvenance { source: u32::from_le_bytes(*b"TK0W"), hz: 100, modulus: 0 },
        halt_records: &[],
        task43_stack: PaintedStack::NONE,
        menu_engine_stack: PaintedStack::NONE,
    }
}

#[unsafe(no_mangle)]
fn xm1_trace_read_clock() -> u32 {
    unsafe { read_volatile(CORE0_TICK) }
}

#[unsafe(no_mangle)]
extern "C" fn xm1_jpeg_retained_enter(target: Target, continuation: Continuation) {
    xm1_trace::retained_enter(Site::RetainedCall as u16, 0, target.0, continuation.0);
}

#[unsafe(no_mangle)]
extern "C" fn xm1_jpeg_retained_return(target: Target, result: ReturnedR0) {
    xm1_trace::retained_return(Site::RetainedCall as u16, 0, target.0, result.0);
}

pub(super) fn mmio(kind: Kind, address: u32, value: u32) {
    xm1_trace::record(Site::JpegRegister as u16, kind, 0, address, value);
}
