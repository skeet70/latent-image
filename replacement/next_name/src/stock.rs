//! Stock's side. It runs on Task 28, after a card scan and after each saved file.

use crate::{settle, taken, Answer, Card, Path};
use core::ptr::{read_volatile, write_volatile};

extern "C" {
    /// 0x70fbfc
    fn next_name_prepare(path: *mut u8, suffix: u32, prefix: u32) -> u32;
    /// `xm1_card_name_free` of `card_create`
    fn next_name_free(path: *const u8) -> u32;
    /// 0x712b4c
    fn next_name_refresh_snapshot();
    /// Defined nowhere: the link fails while any panic of this image is reachable.
    fn xm1_no_panic_is_reachable() -> !;
}

const CONTEXT_SLOT: u32 = 0x91_0204;
const SEQUENCE_LATCH: u32 = 0x1_6bd0;
const FREE: u32 = 0;
const NAME_TAKEN: u32 = 21;

struct Stock {
    context: u32,
}

impl Card for Stock {
    fn counting_prefix(&self) -> bool {
        unsafe { read_volatile((self.context + SEQUENCE_LATCH) as *const u8) != 0 }
    }
    fn next_name(&mut self, path: &mut Path) -> Option<()> {
        (unsafe { next_name_prepare(path.as_mut_ptr(), 0, 0) } == 0).then_some(())
    }
    fn ask(&mut self, path: &Path) -> Answer {
        match unsafe { next_name_free(path.as_ptr()) } {
            FREE => Answer::Free,
            NAME_TAKEN => Answer::Taken,
            _ => Answer::Unreadable,
        }
    }
    fn number_taken(&mut self, path: &Path) {
        taken::number_taken(
            self.context,
            path.as_ptr() as u32,
            |address| unsafe { read_volatile(address as *const u8) },
            |address, value| unsafe { write_volatile(address as *mut u16, value) },
        );
    }
}

/// In place of stock's refresh of the numbers other tasks read.
#[no_mangle]
pub unsafe extern "C" fn xm1_next_name_settle() {
    let context = unsafe { read_volatile(CONTEXT_SLOT as *const u32) };
    settle(&mut Stock { context });
    unsafe { next_name_refresh_snapshot() };
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    unsafe { xm1_no_panic_is_reachable() }
}
