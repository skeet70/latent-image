//! Lens scheduling publications in the canonical task 50 runtime at 0x00942ab0.

#[cfg(target_arch = "arm")]
pub use native::xm1_power_record_helper_76f438;

#[cfg(target_arch = "arm")]
mod native {
    use core::ptr::{read_volatile, write_volatile};

    const RUNTIME: usize = 0x0094_2ab0;

    #[cfg(not(xm1_root_placed))]
    extern "C" {
        fn xm1_power_interrupt_lock() -> u32;
        fn xm1_power_interrupt_unlock(saved: u32);
    }

    /// Task 50's own entry, whichever unit owns it.
    #[cfg(xm1_root_placed)]
    #[no_mangle]
    pub unsafe extern "C" fn xm1_power_record_helper_76f438() -> u32 {
        let take: unsafe extern "C" fn() -> u32 = unsafe { core::mem::transmute(0x0076_f438usize) };
        unsafe { take() }
    }

    #[cfg(not(xm1_root_placed))]
    #[no_mangle]
    pub unsafe extern "C" fn xm1_power_record_helper_76f438() -> u32 {
        let saved = unsafe { xm1_power_interrupt_lock() };
        let sample = unsafe { read_volatile((RUNTIME + 0x74) as *const u32) };
        let current = unsafe { read_volatile(RUNTIME as *const u32) };
        unsafe {
            write_volatile((RUNTIME + 0x70) as *mut u32, current);
            write_volatile((RUNTIME + 0x74) as *mut u32, 0);
            xm1_power_interrupt_unlock(saved);
        }
        sample
    }

    #[no_mangle]
    pub unsafe extern "C" fn xm1_power_record_helper_76fc4c() -> u32 {
        unsafe { read_volatile((RUNTIME + 0x98) as *const u32) }
    }

    /// # Safety
    /// `output` addresses a writable, four-byte-aligned 16-byte lens snapshot.
    #[no_mangle]
    pub unsafe extern "C" fn xm1_power_record_helper_76fb54(output: *mut u8) {
        let position = unsafe { read_volatile((RUNTIME + 0x110) as *const u32) };
        unsafe { write_volatile(output.cast::<u16>(), position as u16); }
        for offset in [4usize, 8, 12] {
            let value = unsafe { read_volatile((RUNTIME + 0x110 + offset) as *const u32) };
            unsafe { write_volatile(output.add(offset).cast::<u32>(), value); }
        }
    }
}
