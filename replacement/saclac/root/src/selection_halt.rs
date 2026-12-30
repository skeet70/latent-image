use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Set before task 43 halts on a Command17 whose word 0 names no known sender, with that word.
#[repr(C)]
pub struct SelectionHalt {
    pub halted: AtomicBool,
    pub sender: AtomicU32,
}

#[used]
#[no_mangle]
pub static XM1_SACLAC_SELECTION_HALT: SelectionHalt = SelectionHalt { halted: AtomicBool::new(false), sender: AtomicU32::new(0) };

pub fn halt(sender: u32) -> ! {
    XM1_SACLAC_SELECTION_HALT.sender.store(sender, Ordering::Relaxed);
    XM1_SACLAC_SELECTION_HALT.halted.store(true, Ordering::Release);
    #[cfg(xm1_c1)]
    xm1_trace::halt(0x0403, 0, 0, sender);
    stop(sender)
}

#[cfg(all(target_arch = "arm", xm1_root_placed))]
fn stop(_: u32) -> ! {
    extern "C" { fn xm1_root_halt(line: u32) -> !; }
    unsafe { xm1_root_halt(line!()) }
}

#[cfg(all(target_arch = "arm", not(xm1_root_placed)))]
fn stop(_: u32) -> ! {
    unsafe { core::arch::asm!("cpsid if", "2: b 2b", options(noreturn, nostack)) }
}

#[cfg(not(target_arch = "arm"))]
fn stop(sender: u32) -> ! {
    panic!("Command17 sender {sender:#x} is unknown")
}

#[cfg(test)]
#[test]
fn the_halt_records_the_unknown_sender_before_it_stops() {
    assert!(std::panic::catch_unwind(|| halt(0xc17)).is_err());
    assert!(XM1_SACLAC_SELECTION_HALT.halted.load(Ordering::Acquire));
    assert_eq!(XM1_SACLAC_SELECTION_HALT.sender.load(Ordering::Relaxed), 0xc17);
}
