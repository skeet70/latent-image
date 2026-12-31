//! Stock's side. It runs on Task 28, after a card scan and after each saved file.

use crate::{settle, taken, Answer, Card, Path};
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

extern "C" {
    /// 0x70fbfc
    fn next_name_prepare(path: *mut u8, suffix: u32, prefix: u32) -> u32;
    /// `xm1_card_name_free` of `card_create`
    fn next_name_free(path: *const u8) -> u32;
    /// 0x70fb68: the next picture's folder and file number, 0 when a card has them.
    fn next_name_numbers(folder: *mut u16, file: *mut u16) -> u32;
    /// 0x712b4c
    fn next_name_refresh_snapshot();
    /// Defined nowhere: the link fails while any panic of this image is reachable.
    fn xm1_no_panic_is_reachable() -> !;
}

const CONTEXT_SLOT: u32 = 0x91_0204;
const SEQUENCE_LATCH: u32 = 0x1_6bd0;
const FREE: u32 = 0;
const NAME_TAKEN: u32 = 21;
const CARD_NEEDS_CHECK: u32 = 40;
const FOLDER_FULL: u32 = 41;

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
            CARD_NEEDS_CHECK => Answer::NeedsCheck,
            FOLDER_FULL => Answer::FolderFull,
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

/// A [`crate::NextName`] in the top byte, and below it the [`numbers`] it is about.
static SETTLED: AtomicU32 = AtomicU32::new(0);
const ANSWER: u32 = 24;

/// The next picture's folder and file number in one word, or 0 when no card has them.
fn numbers() -> u32 {
    let (mut folder, mut file) = (0, 0);
    let status = unsafe { next_name_numbers(&mut folder, &mut file) };
    if status == 0 { u32::from(folder) << 14 | u32::from(file) } else { 0 }
}

/// In place of stock's refresh of the numbers other tasks read.
#[no_mangle]
pub unsafe extern "C" fn xm1_next_name_settle() {
    let context = unsafe { read_volatile(CONTEXT_SLOT as *const u32) };
    let settled = settle(&mut Stock { context });
    unsafe { next_name_refresh_snapshot() };
    SETTLED.store((settled as u32) << ANSWER | numbers(), Relaxed);
}

/// A [`crate::NextName`], or 0 when the next number has not been settled. For any task; asks no card.
#[no_mangle]
pub extern "C" fn xm1_next_name_state() -> u32 {
    let settled = SETTLED.load(Relaxed);
    if settled << (32 - ANSWER) == numbers() << (32 - ANSWER) { settled >> ANSWER } else { 0 }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    unsafe { xm1_no_panic_is_reachable() }
}
