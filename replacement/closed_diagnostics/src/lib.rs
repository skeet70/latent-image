#![no_std]

//! Stock's entries into closed diagnostics, each with the answer its callers take as done.

use core::ptr::write_volatile;

/// The block address stock starts a diagnostic record at.
const RECORD_START: u32 = 0x42e4_0000;
/// Stock's answer to a service command that the configuration does not allow.
const NOT_CONFIGURED: i32 = 2;

macro_rules! nothing {
    ($($name:ident $section:literal)*) => { $(
        #[no_mangle]
        #[link_section = $section]
        extern "C" fn $name() {}
    )* };
}

macro_rules! answer {
    ($value:expr; $($name:ident $section:literal)*) => { $(
        #[no_mangle]
        #[link_section = $section]
        extern "C" fn $name() -> i32 { $value }
    )* };
}

macro_rules! no_record {
    ($($name:ident $section:literal)*) => { $(
        /// The place after the last record when the store holds none.
        #[no_mangle]
        #[link_section = $section]
        unsafe extern "C" fn $name(block: *mut u32, offset: *mut u32) {
            unsafe {
                write_volatile(offset, 0);
                write_volatile(block, RECORD_START);
            }
        }
    )* };
}

nothing! {
    xm1_closed_append_event ".entry.726478"
    xm1_closed_add_count ".entry.727498"
    xm1_closed_count_7 ".entry.7279fc"
    xm1_closed_count_11 ".entry.727a50"
    xm1_closed_count_10 ".entry.727a6c"
    xm1_closed_count_9 ".entry.727a88"
    xm1_closed_count_2 ".entry.727aa4"
    xm1_closed_count_1 ".entry.727ac0"
    xm1_closed_initialize_records ".entry.727f24"
    xm1_closed_report_status ".entry.72835c"
    xm1_closed_initialize_trace ".entry.7284ec"
    xm1_closed_set_load_test ".entry.73ac2c"
    xm1_closed_send_notification ".entry.ed1518"
    xm1_closed_storage_command ".entry.ed4abc"
    xm1_closed_watch_keys ".entry.ed4afc"
}

answer! { 0;
    xm1_closed_read_byte ".entry.72834c"
    xm1_closed_start_demo ".entry.73d828"
    xm1_closed_debug_command ".entry.ed1508"
    xm1_closed_debug_event ".entry.ed19e4"
    xm1_closed_start_step ".entry.ed4acc"
}

answer! { NOT_CONFIGURED;
    xm1_closed_copy_to ".entry.647b1c"
    xm1_closed_copy_from ".entry.647b78"
}

no_record! {
    xm1_closed_find_tail ".entry.727d78"
    xm1_closed_find_second_tail ".entry.7282c4"
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { core::arch::asm!("udf #0", options(noreturn)) }
}
