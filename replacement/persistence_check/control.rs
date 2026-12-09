//! Link controls for the persistence check: one entry, compiled once per reference shape
//! (`--cfg control_*`). `refused` keeps storage-boundary.S's backup-write stub linked and
//! unreferenced, as the C1 bank does; every other shape adds one unrefused writer reference.
#![no_std]

extern "C" {
    fn xm1_storage_status32(value: u32);
    #[cfg(control_stub_call)]
    fn xm1_storage_write(key: u32, value: u32, mode: u32) -> i32;
    #[cfg(any(control_linker_symbol, control_veneer))]
    fn file_service_after_written_close(index: u32);
}

#[cfg(control_literal)]
#[no_mangle]
pub static XM1_CONTROL_WRITER: u32 = 0x0071_141c;

#[no_mangle]
pub extern "C" fn xm1_control_entry(argument: u32) -> u32 {
    unsafe { xm1_storage_status32(argument) };
    #[cfg(control_stub_call)]
    unsafe { xm1_storage_write(0x0f, argument, 0) };
    #[cfg(any(control_linker_symbol, control_veneer))]
    unsafe { file_service_after_written_close(argument) };
    let result = argument;
    #[cfg(control_literal)]
    let result = unsafe { core::ptr::read_volatile(core::ptr::addr_of!(XM1_CONTROL_WRITER)) };
    result
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
