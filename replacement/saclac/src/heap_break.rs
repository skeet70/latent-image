//! `runtime_extend_heap_break` (`I4:72b110`, newlib's sbrk), published as a branch to `xm1_saclac_heap_extend`. The
//! general heap ends at the fixed image; stock's ends at image 5. A request stock would grant past the fixed image
//! halts with the break and the request recorded; one stock would refuse is refused the same way.

/// Stock's ceiling, the start of image 5.
pub const STOCK_CEILING: u32 = 0x00bf_1a00;
/// Bytes a granted break keeps below its ceiling (`I4:72b124`).
const GUARD: u32 = 0x20;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Extension {
    /// The new break.
    Granted(u32),
    /// `errno` 12 and `-1`, as stock.
    Refused,
    /// Stock would grant it; `ceiling` does not.
    Halt,
}

/// Stock's unsigned compare of `previous + increment + 0x20` against each ceiling, so a negative increment trims.
pub fn extend(previous: u32, increment: i32, ceiling: u32) -> Extension {
    let end = previous.wrapping_add((increment as u32).wrapping_add(GUARD));
    if end > STOCK_CEILING {
        Extension::Refused
    } else if end > ceiling {
        Extension::Halt
    } else {
        Extension::Granted(previous.wrapping_add(increment as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CEILING: u32 = 0x00a9_b880;

    #[test]
    fn grants_up_to_the_guard_below_the_ceiling() {
        assert_eq!(extend(0x00a9_a000, 0x1000, CEILING), Extension::Granted(0x00a9_b000));
        assert_eq!(extend(0x00a9_a000, 0x1860, CEILING), Extension::Granted(0x00a9_b860));
    }

    #[test]
    fn halts_where_stock_would_grant() {
        assert_eq!(extend(0x00a9_b000, 0x1000, CEILING), Extension::Halt);
        assert_eq!(extend(0x00a9_a000, 0x1861, CEILING), Extension::Halt);
        assert_eq!(extend(0x00a9_b000, 0x0015_69e0, CEILING), Extension::Halt);
    }

    #[test]
    fn refuses_past_stocks_ceiling() {
        assert_eq!(extend(0x00a9_b000, 0x0015_69e1, CEILING), Extension::Refused);
        assert_eq!(extend(0x00a9_b000, 0x0100_0000, CEILING), Extension::Refused);
    }

    #[test]
    fn trims_with_a_negative_increment() {
        assert_eq!(extend(0x00ab_b000, -0x2_3000, 0x00ac_a880), Extension::Granted(0x00a9_8000));
        assert_eq!(extend(0x00a9_b000, 0, CEILING), Extension::Granted(0x00a9_b000));
    }
}

#[cfg(target_arch = "arm")]
mod target {
    use super::{extend, Extension};
    use core::ptr::{addr_of_mut, read_volatile, write_volatile};
    use menu_engine::halt::{halt, Halt, HaltClass, UnitEntry};

    const BREAK: *mut u32 = 0x0082_9a08 as *mut u32;
    const ENOMEM: i32 = 12;
    /// The general heap's ceiling. The `-park-control-heap-ceiling` bank lowers it to the C1 candidate's image base
    /// `0x00abf600` so the heap-ceiling halt is reachable on base, inside stock malloc's allocator lock. Never ships.
    #[cfg(not(saclac_park_control_heap_ceiling))]
    const CEILING: u32 = xm1_fixed_image_layout::IMAGE_BASE;
    #[cfg(saclac_park_control_heap_ceiling)]
    const CEILING: u32 = 0x00ab_f600;

    /// Magic `RBHP`, the break and the request of a halted extension.
    #[repr(C)]
    pub struct HeapHaltRecord { magic: u32, break_word: u32, increment: u32 }

    #[no_mangle]
    #[allow(non_upper_case_globals)]
    pub static mut rb_heap_halt_record: HeapHaltRecord = HeapHaltRecord { magic: 0x5048_4252, break_word: 0, increment: 0 };

    /// `errno` is newlib's reentrancy structure, whose first word is the error.
    #[no_mangle]
    pub unsafe extern "C" fn xm1_saclac_heap_extend(errno: *mut i32, increment: i32) -> u32 {
        let previous = unsafe { read_volatile(BREAK) };
        match extend(previous, increment, CEILING) {
            Extension::Granted(next) => {
                unsafe { write_volatile(BREAK, next) };
                previous
            }
            Extension::Refused => {
                #[cfg(xm1_c1)]
                xm1_trace::heap_refusal(crate::c1::HEAP_REFUSED, 0, previous, increment as u32);
                unsafe { write_volatile(errno, ENOMEM) };
                u32::MAX
            }
            Extension::Halt => {
                let record = addr_of_mut!(rb_heap_halt_record);
                unsafe {
                    write_volatile(addr_of_mut!((*record).break_word), previous);
                    write_volatile(addr_of_mut!((*record).increment), increment as u32);
                }
                #[cfg(xm1_c1)]
                xm1_trace::heap_refusal(crate::c1::HEAP_CEILING, 0, previous, increment as u32);
                halt(Halt { entry: UnitEntry::HeapBreak, class: HaltClass::HeapCeiling, argument: increment as u32 })
            }
        }
    }
}
