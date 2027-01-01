#![no_std]

mod ports;

#[panic_handler]
#[link_section = ".text.panic_forbidden"]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    unsafe { core::arch::asm!("udf #0", options(noreturn, nomem, nostack)) }
}

use ports::{Retained, State};
use xm1_saclac_profile_geometry::{
    controller::{status_code, ProfileGeometry},
    diagnostics::white_balance,
    ports::StockCode,
    profile::Profiles,
    stock::StockTables,
};

fn controller() -> ProfileGeometry<State, Retained, StockTables> {
    ProfileGeometry::new(State, Retained, Profiles::new(StockTables))
}

#[no_mangle]
pub extern "C" fn xm1_p8_set_auxiliary(value: u32) -> u32 {
    controller().set_auxiliary_setting(value);
    0
}

#[no_mangle]
pub extern "C" fn xm1_p8_get_auxiliary() -> u32 { controller().auxiliary_setting() }

#[no_mangle]
pub extern "C" fn xm1_p8_hold_flash(held: u32) { controller().hold_flash_line(held != 0); }

#[no_mangle]
pub extern "C" fn xm1_p8_filter_level(kind: u32, level: i16) -> u32 {
    status_code(controller().set_filter_level(kind, level))
}

#[no_mangle]
pub extern "C" fn xm1_p8_start_faces(completion: u32, record_kind: u32) -> u32 {
    status_code(controller().start_faces(StockCode(completion), record_kind))
}

#[no_mangle]
pub extern "C" fn xm1_p8_start_geometry(mode: u32, selection: u32, record_kind: u32, completion: u32) -> u32 {
    status_code(controller().start_geometry(mode, selection, record_kind, StockCode(completion)))
}

#[no_mangle]
pub extern "C" fn xm1_p8_close_faces() -> u32 { status_code(controller().shut_down_faces()) }

/// # Safety
/// `output` must be writable for six bytes and may be unaligned.
#[no_mangle]
pub unsafe extern "C" fn xm1_p8_white_balance(output: *mut [u16; 3]) -> *mut [u16; 3] {
    unsafe { output.write_unaligned(white_balance(&State)) };
    output
}
