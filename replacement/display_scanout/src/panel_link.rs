//! The LCD register write published at stock 0x6d3e64 (Task 34), over the retained stock serial driver.

use crate::panel_device::{register_write, PanelRegister, SerialHandle, SerialLink, SerialResidue, SerialStatus};
use crate::progress;

extern "C" {
    fn panel_task_priority(task: u32, priority: *mut u32) -> i32;
    fn panel_set_task_priority(task: u32, priority: u32) -> i32;
    fn panel_serial_open(descriptor: u32, mode: u32, handle: *mut u32) -> i32;
    fn panel_serial_start(handle: u32, delay: u32) -> i32;
    fn panel_serial_status(handle: u32, status: *mut u32) -> i32;
    fn panel_serial_stop(handle: u32) -> i32;
    fn panel_serial_close(handle: u32) -> i32;
    fn panel_diagnostic(category: u32, code: u32) -> i32;
    fn xm1_scanout_panel_serial_write(handle: u32, word: u32, residue: u32) -> i32;
}

// Stock `driver_write_output_word_1c` (0x64c4e0) reads its FIFO-control local from its entry SP-20 without
// storing it. The shim stores the residue there and enters the stock write with its own caller's SP.
core::arch::global_asm!(
    ".section .text.xm1_scanout_panel_serial_write,\"ax\",%progbits",
    ".arm",
    ".global xm1_scanout_panel_serial_write",
    ".type xm1_scanout_panel_serial_write,%function",
    ".p2align 2",
    "xm1_scanout_panel_serial_write:",
    "str r2, [sp, #-20]",
    "b panel_serial_write",
    ".size xm1_scanout_panel_serial_write, . - xm1_scanout_panel_serial_write",
);

struct StockSerial;
impl SerialLink for StockSerial {
    fn task_priority(&mut self) -> Result<u32, i32> {
        let mut saved = 0;
        match unsafe { panel_task_priority(0, &mut saved) } { 0 => Ok(saved), status => Err(status) }
    }
    fn set_task_priority(&mut self, priority: u32) -> i32 { unsafe { panel_set_task_priority(0, priority) } }
    fn open(&mut self) -> Result<SerialHandle, i32> {
        let mut handle = 0;
        match unsafe { panel_serial_open(1, 0, &mut handle) } { 0 => Ok(SerialHandle(handle)), status => Err(status) }
    }
    fn configure(&mut self, handle: SerialHandle) -> i32 {
        let result = unsafe { panel_serial_start(handle.0, 1) };
        if result != 0 { progress::panel_configure_failed(); }
        result
    }
    fn write(&mut self, handle: SerialHandle, word: u16, residue: SerialResidue) {
        progress::panel_residue(residue.0);
        unsafe { let _ = xm1_scanout_panel_serial_write(handle.0, u32::from(word), residue.0); }
    }
    fn status(&mut self, handle: SerialHandle) -> SerialStatus {
        let mut status = [0u32; 7];
        unsafe { let _ = panel_serial_status(handle.0, status.as_mut_ptr()); }
        SerialStatus { transferred: status[0] == 1, failed: status[1] == 1 }
    }
    fn stop(&mut self, handle: SerialHandle) { unsafe { let _ = panel_serial_stop(handle.0); } }
    fn close(&mut self, handle: SerialHandle) -> i32 { unsafe { panel_serial_close(handle.0) } }
    fn open_failed(&mut self) { unsafe { let _ = panel_diagnostic(2, 0x33); } }
}

/// # Safety
///
/// Called from Task 34 through the branch at 0x6d3e64, with stock's serial driver and task services in place.
#[no_mangle]
pub unsafe extern "C" fn xm1_scanout_panel_register_write(register: u32, value: u32) -> i32 {
    let (register, value) = (register as u8, value as u16);
    progress::panel_write_enter(register, value);
    let result = register_write(PanelRegister(register), value, &mut StockSerial);
    progress::panel_write_leave(result);
    result
}
