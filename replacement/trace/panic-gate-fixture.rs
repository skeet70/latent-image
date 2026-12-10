//! A linked image for `//replacement/trace:panic-gate-tests`: `fixture_normal` calls the trace's
//! normal-operation entries with whatever arguments it is given, and `fixture_panics` indexes a table
//! with an unchecked index, so it reaches the panic handler. Nothing here runs; the gate only walks it.
#![no_std]

use xm1_trace::*;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

#[no_mangle]
pub fn xm1_trace_config() -> Config<'static> {
    Config {
        build_id: 1,
        clock: ClockProvenance { source: 0, hz: 0, modulus: 0 },
        halt_records: &[],
        task43_stack: PaintedStack::NONE,
        menu_engine_stack: PaintedStack::NONE,
    }
}

#[no_mangle]
pub fn xm1_trace_read_clock() -> u32 {
    // SAFETY: a fixture never executed; the gate only reads its code.
    unsafe { core::ptr::read_volatile(0x4000_0000 as *const u32) }
}

const GUARD: Budgeted = Budgeted::new(0x0390, 32);

#[no_mangle]
pub extern "C" fn fixture_normal(table: u16, index: u16, word: u32) {
    dispatched(CensusSet::Modal, table, index);
    dispatched(CensusSet::SaclacAction, index, table);
    count(table);
    record(table, Kind::PeerPost, 0, word, 0);
    milestone(word, 0);
    storage_untrusted(table, word, 0);
    GUARD.persist_refused_from(0, word, word, 1, 2, 3, word, 4);
    refresh_stack_marks();
}

static TABLE: [u8; 4] = [1, 2, 3, 4];

#[no_mangle]
#[inline(never)]
pub extern "C" fn fixture_panics(index: usize) -> u8 {
    TABLE[index]
}

#[no_mangle]
pub extern "C" fn fixture_entry(table: u16, index: usize) -> u8 {
    fixture_normal(table, table, index as u32);
    fixture_panics(index)
}
