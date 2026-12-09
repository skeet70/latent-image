//! The published refusers: one A32 trampoline per guard saves r0-r3 and LR, calls
//! `xm1_c1_guard_refuse(index, frame)` and returns its status to the stock caller. The frame is
//! `[r0, r1, r2, r3, r12, lr]` with the caller's stack arguments directly above it.

use crate::{refuse, symbol_is, Frame, Memory, Sink, ENTRIES};

macro_rules! trampolines {
    ($($symbol:literal = $index:literal),* $(,)?) => {
        $(const _: () = assert!(symbol_is($index, $symbol));)*
        core::arch::global_asm!(
            ".section .text.xm1_c1_guards,\"ax\",%progbits",
            ".arm",
            $(
                concat!(".global ", $symbol),
                concat!(".type ", $symbol, ",%function"),
                ".p2align 2",
                concat!($symbol, ":"),
                "push {{r0, r1, r2, r3, r12, lr}}",
                concat!("mov r0, #", stringify!($index)),
                "mov r1, sp",
                "bl xm1_c1_guard_refuse",
                "add sp, sp, #16",
                "pop {{r12, pc}}",
                concat!(".size ", $symbol, ", . - ", $symbol),
            )*
        );
    };
}

#[cfg(not(guard_issuers_only))]
trampolines!(
    "xm1_c1_guard_write_physical_blocks" = 0,
    "xm1_c1_guard_erase_physical_blocks" = 1,
    "xm1_c1_guard_write_mapped_blocks" = 2,
    "xm1_c1_guard_erase_mapped_blocks" = 3,
    "xm1_c1_guard_write_mapped_blocks_default" = 4,
    "xm1_c1_guard_write_mapped_bytes" = 5,
    "xm1_c1_guard_raw_erase" = 6,
    "xm1_c1_guard_raw_write" = 7,
    "xm1_c1_guard_trailer_erase" = 8,
    "xm1_c1_guard_firmware_write" = 9,
    "xm1_c1_guard_configuration_flush_all" = 10,
    "xm1_c1_guard_configuration_flush" = 11,
    "xm1_c1_guard_backup_write" = 17,
);

trampolines!(
    "xm1_c1_guard_write_pages" = 12,
    "xm1_c1_guard_write_pages_dma" = 13,
    "xm1_c1_guard_write_transfer" = 14,
    "xm1_c1_guard_erase_block" = 15,
    "xm1_c1_guard_erase_repeated" = 16,
);

struct Guest;

impl Memory for Guest {
    fn read(&self, address: u32) -> u32 {
        // SAFETY: a stock structure the guarded caller passed, or a stock word named in `lib.rs`;
        // all are mapped and word-aligned in the composed image.
        unsafe { core::ptr::read_volatile(address as usize as *const u32) }
    }

    fn write(&mut self, address: u32, value: u32) {
        // SAFETY: an out-parameter word the stock function itself stores on its failure path.
        unsafe { core::ptr::write_volatile(address as usize as *mut u32, value) }
    }

    fn write_byte(&mut self, address: u32, value: u8) {
        // SAFETY: as `write`, a byte out-parameter.
        unsafe { core::ptr::write_volatile(address as usize as *mut u8, value) }
    }
}

struct Trace;

impl Sink for Trace {
    fn retained_enter(&mut self, site: u16, target: u32, return_address: u32) {
        xm1_trace::retained_enter(site, 0, target, return_address);
    }

    fn persist_refused(&mut self, site: u16, op: u8, record_kind: u8, layer: u8, offset: u32, length: u32) {
        xm1_trace::persist_refused(site, 0, op, record_kind, layer, offset, length);
    }
}

/// # Safety
///
/// Called only by the trampolines above: `index` is one of their literals and `frame` their six
/// saved words.
#[no_mangle]
pub unsafe extern "C" fn xm1_c1_guard_refuse(index: u32, frame: *const u32) -> i32 {
    // SAFETY: the trampoline's six saved words.
    let word = |slot: usize| unsafe { core::ptr::read(frame.add(slot)) };
    let frame_words = Frame { args: [word(0), word(1), word(2), word(3)], lr: word(5), stack: frame as u32 + 24 };
    refuse(ENTRIES[index as usize].guard, &frame_words, &mut Guest, &mut Trace)
}
