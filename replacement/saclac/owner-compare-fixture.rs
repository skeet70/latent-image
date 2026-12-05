#![no_std]

// Synthetic ARM storage, linked twice at distinct bases from the same object archive.
#[repr(C)]
pub struct Payload {
    value: u8,
    owned: &'static u32,
    stock: *const u32,
    callback: unsafe extern "C" fn() -> u32,
    integer: u32,
    choice: Choice,
    end: *const (),
}

#[repr(C, u32)]
pub enum Choice {
    Absent,
    Present(u32),
}

unsafe extern "C" {
    static stock: u32;
    static OWNER_END: u8;
    fn initialize() -> u32;
}

#[unsafe(no_mangle)]
pub static TARGET: u32 = 1;
#[unsafe(no_mangle)]
pub static OTHER: u32 = 2;

#[unsafe(no_mangle)]
#[unsafe(link_section = ".owner")]
pub static mut OWNER: Payload = Payload {
    value: 7,
    owned: &TARGET,
    stock: &raw const stock,
    callback: initialize,
    integer: 0,
    choice: Choice::Absent,
    end: (&raw const OWNER_END).cast(),
};

#[unsafe(no_mangle)]
#[unsafe(link_section = ".readiness")]
pub static mut READY: bool = false;

#[repr(transparent)]
pub struct StockCallbackWord(u32);

#[repr(C)]
pub struct Cells {
    first: StockCallbackWord,
    second: StockCallbackWord,
}

#[unsafe(no_mangle)]
#[unsafe(link_section = ".cells")]
pub static mut CELLS: Cells = Cells { first: StockCallbackWord(0), second: StockCallbackWord(0) };

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop { core::hint::spin_loop(); }
}
