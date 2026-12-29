#![cfg(target_arch = "arm")]

use xm1_saclac_interface::{Completion, stock::StockCallbackWord};
use xm1_saclac_shared::stock::{Guest, Machine};
use crate::completion_callbacks::post;

fn trace(word: u32) {
    if Guest.enter(0x69_f8fc, &[0x24e]) == 1 { Guest.enter(0x72_872c, &[word as usize]); }
}

#[no_mangle]
#[cfg_attr(xm1_root_thumb, instruction_set(arm::a32))] pub extern "C" fn xm1_saclac_root_round_search_mode(status: u32) {
    post(&crate::peer_context::Poster::new(xm1_kernel::SlotTable), Completion::Image45, &status.to_le_bytes()).expect("round search-mode completion");
}

fn pair(completion: Completion, first: u32, second: u32, marker: u32) {
    let mut bytes = [0; 8];
    bytes[..4].copy_from_slice(&first.to_le_bytes());
    bytes[4..].copy_from_slice(&second.to_le_bytes());
    trace(marker);
    post(&crate::peer_context::Poster::new(xm1_kernel::SlotTable), completion, &bytes).expect("round pair completion");
}

/// 0xf3a3f8: calc's status and its result record, collected by 0xf3a4c0.
#[no_mangle]
#[cfg_attr(xm1_root_thumb, instruction_set(arm::a32))] pub extern "C" fn xm1_saclac_root_round_window(status: u32, result: u32) {
    pair(Completion::Calculation8d, status, result, 0x1110_7000);
}

#[cfg(not(xm1_root_placed))]
#[no_mangle]
pub extern "C" fn xm1_saclac_root_round_auxiliary(first: u32, second: u32) {
    pair(Completion::Calculation8a, first, second, 0x1110_4000);
}

#[cfg(xm1_root_placed)]
use core1::xm1_saclac_root_round_auxiliary;

/// Callbacks of tasks on core 1, whose interrupt exits do not restore Thumb IT state: no Thumb code is reachable from
/// here (`check-fixed-image --callback-stacks`).
#[cfg(xm1_root_placed)]
mod core1 {
    /// 0x72503c's message.
    #[repr(C)]
    struct Message { operation: u16, sender: u8, destination: u8, length: u32, payload: *const [u32; 2] }

    const CALCULATION_8A: u16 = 0x3b8a;
    const ROOT_QUEUE: u8 = 43;
    const NO_TASK: u8 = 0xff;

    unsafe extern "C" {
        fn xm1_stock_adjustment_byte(key: u32) -> u32;
        fn xm1_stock_trace(word: u32);
        fn xm1_stock_current_task() -> u32;
        fn xm1_stock_post(queue: u32, message: *const Message) -> u32;
        fn rb_unit_panic_enter();
        fn rb_unit_panic(location: *const u8, line: u32, column: u32) -> !;
    }

    /// Task 45 (calc1), 0xf37854.
    #[no_mangle]
    #[instruction_set(arm::a32)]
    pub extern "C" fn xm1_saclac_root_round_auxiliary(first: u32, second: u32) {
        let payload = [first, second];
        unsafe {
            if xm1_stock_adjustment_byte(0x24e) == 1 { xm1_stock_trace(0x1110_4000); }
            let sender = match xm1_stock_current_task() as u8 { 0 => NO_TASK, task => task };
            let message = Message { operation: CALCULATION_8A, sender, destination: ROOT_QUEUE, length: 8, payload: &payload };
            if xm1_stock_post(ROOT_QUEUE as u32, &message) != 0 {
                rb_unit_panic_enter();
                rb_unit_panic(usize::MAX as *const u8, line!(), 0);
            }
        }
    }
}

#[no_mangle]
#[cfg_attr(xm1_root_thumb, instruction_set(arm::a32))] pub extern "C" fn xm1_saclac_root_round_source(source: u32) {
    let bytes = crate::stock::acquisition::read_record::<6>(&Guest, xm1_saclac_interface::calc::SharedAddress(source));
    trace(0x1110_5000);
    post(&crate::peer_context::Poster::new(xm1_kernel::SlotTable), Completion::Calculation9a, &bytes).expect("round source completion");
}

pub fn callbacks() -> crate::round_services::Callbacks {
    crate::round_services::Callbacks {
        search_mode: StockCallbackWord(xm1_saclac_root_round_search_mode as *const () as u32),
        window: StockCallbackWord(xm1_saclac_root_round_window as *const () as u32),
        auxiliary: StockCallbackWord(xm1_saclac_root_round_auxiliary as *const () as u32),
        source: StockCallbackWord(xm1_saclac_root_round_source as *const () as u32),
        image: StockCallbackWord(super::callbacks::xm1_saclac_root_image_finished as *const () as u32),
        snapshot: StockCallbackWord(super::callbacks::xm1_saclac_root_snapshot_finished as *const () as u32),
    }
}
