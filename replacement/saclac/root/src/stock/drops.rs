//! Messages and flag signals the kernel refused. Stock's callbacks ignore the status and lose them.

use core::sync::atomic::{AtomicU32, Ordering};
use xm1_kernel::Header;

/// The count, then the first refusal: a message's operation, its sender in bits 16..24 and its queue in bits 24..32, or
/// `SIGNAL`.
#[repr(C)]
struct Drops { count: AtomicU32, first: AtomicU32 }

const SIGNAL: u32 = u32::MAX;

#[cfg(all(target_arch = "arm", xm1_root_placed))]
fn drops() -> &'static Drops {
    unsafe extern "C" { static XM1_ROOT_DROPS: Drops; }
    unsafe { &XM1_ROOT_DROPS }
}

#[cfg(not(all(target_arch = "arm", xm1_root_placed)))]
fn drops() -> &'static Drops {
    static DROPS: Drops = Drops { count: AtomicU32::new(0), first: AtomicU32::new(0) };
    &DROPS
}

fn record(word: u32) {
    let drops = drops();
    let _ = drops.first.compare_exchange(0, word, Ordering::Relaxed, Ordering::Relaxed);
    drops.count.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn message(header: Header) {
    record(u32::from(header.operation) | u32::from(header.sender) << 16 | u32::from(header.destination) << 24);
}

pub(crate) fn signal() { record(SIGNAL); }
