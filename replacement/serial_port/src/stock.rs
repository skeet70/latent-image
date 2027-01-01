use crate::descriptor::{Port, Select};
use crate::port::{address, DmaKind, DmaStatus, Error, Interrupts, Mode, Pause, Platform, Refused, Register, Table, Word};
use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};

const FIRST_PORT_SEMAPHORE: u32 = 21;
const MISSING_PORT_SEMAPHORE: u32 = 0x64_cd50;
const FOREVER: i32 = -1;
const LATCHES: u32 = 0xfff8_9000;

extern "C" {
    static xm1_serial_table: Table;
    fn xm1_serial_enter_critical() -> u32;
    fn xm1_serial_leave_critical(saved: u32);
    fn xm1_serial_mask() -> u32;
    fn xm1_serial_unmask(saved: u32);
    fn xm1_serial_wait(semaphore: u32, timeout: i32) -> i32;
    fn xm1_serial_signal(semaphore: u32) -> i32;
    fn xm1_serial_spin(microseconds: u32);
    fn xm1_serial_allocate_handle(index: u32, count: u32, handles: *mut u32) -> i32;
    fn xm1_serial_dma_open(kind: u32, channel: *mut u32) -> i32;
    fn xm1_serial_dma_close(channel: u32) -> i32;
    fn xm1_serial_dma_stop(channel: u32) -> i32;
}

fn answered(status: i32) -> Result<(), Refused> { if status == 0 { Ok(()) } else { Err(Refused) } }
fn table() -> &'static Table { unsafe { &*(&raw const xm1_serial_table) } }

struct Camera;
impl Platform for Camera {
    fn mask(&mut self) -> Interrupts { Interrupts(unsafe { xm1_serial_mask() }) }
    fn unmask(&mut self, saved: Interrupts) { unsafe { xm1_serial_unmask(saved.0) } }
    fn read(&mut self, port: Port, register: Register) -> u32 { unsafe { read_volatile(address(port, register) as *const u32) } }
    fn write(&mut self, port: Port, register: Register, value: u32) { unsafe { write_volatile(address(port, register) as *mut u32, value) } }
    fn drive(&mut self, select: Select, high: bool) {
        let latch = LATCHES + 0x40 * u32::from(select.bank);
        unsafe { write_volatile(latch as *mut u32, 0x1_0000 << select.bit | u32::from(high) << select.bit) }
    }
    fn delay(&mut self, microseconds: u8) { unsafe { xm1_serial_spin(u32::from(microseconds)) } }
    #[cfg(feature = "without_pauses")]
    fn pause(&mut self, _: Pause) {}
    #[cfg(not(feature = "without_pauses"))]
    fn pause(&mut self, pause: Pause) {
        unsafe { asm!("1: subs {rounds}, {rounds}, #1", "bne 1b", rounds = inout(reg) pause.0 => _, options(nomem, nostack)) }
    }
    fn acquire(&mut self, port: Port) -> Result<(), Refused> { answered(unsafe { xm1_serial_wait(FIRST_PORT_SEMAPHORE + port as u32, FOREVER) }) }
    fn acquire_missing_port(&mut self) { unsafe { xm1_serial_wait(MISSING_PORT_SEMAPHORE, FOREVER) }; }
    fn release(&mut self, port: Port) -> Result<(), Refused> { answered(unsafe { xm1_serial_signal(FIRST_PORT_SEMAPHORE + port as u32) }) }
    fn allocate(&mut self, port: Port, handles: &[Word; 4]) -> Result<(), Refused> {
        unsafe {
            let saved = xm1_serial_enter_critical();
            let status = xm1_serial_allocate_handle(port as u32, 4, handles[0].address());
            xm1_serial_leave_critical(saved);
            answered(status)
        }
    }
    fn dma_open(&mut self, kind: DmaKind, channel: &Word) -> DmaStatus { DmaStatus(unsafe { xm1_serial_dma_open(kind as u32, channel.address()) }) }
    fn dma_close(&mut self, channel: &Word) { unsafe { xm1_serial_dma_close(channel.get()) }; }
    fn dma_stop(&mut self, channel: &Word) { unsafe { xm1_serial_dma_stop(channel.get()) }; }
}

fn status(result: Result<(), Error>) -> i32 { result.map_or_else(|error| error as i32, |()| 0) }

/// # Safety
///
/// `handle` is writable. Called from a task on core 0.
#[no_mangle]
unsafe extern "C" fn xm1_serial_open(descriptor: u32, mode: u32, handle: *mut u32) -> i32 {
    let mode = if mode == 1 { Mode::One } else { Mode::Other };
    match table().open(&mut Camera, descriptor, mode) {
        Ok(opened) => {
            unsafe { handle.write(opened.handle) };
            opened.dma.0
        }
        Err(error) => error as i32,
    }
}
#[no_mangle]
extern "C" fn xm1_serial_close(handle: u32) -> i32 { status(table().close(&mut Camera, handle)) }
#[no_mangle]
extern "C" fn xm1_serial_start(handle: u32, delay: u32) -> i32 { status(table().start(&mut Camera, handle, delay as u8)) }
#[no_mangle]
extern "C" fn xm1_serial_stop(handle: u32) -> i32 { status(table().stop(&mut Camera, handle)) }
#[no_mangle]
extern "C" fn xm1_serial_send(handle: u32, value: u32) -> i32 { status(table().send(&mut Camera, handle, value as u16)) }
/// # Safety
///
/// `value` is writable.
#[no_mangle]
unsafe extern "C" fn xm1_serial_receive(handle: u32, value: *mut u16) -> i32 {
    status(table().receive(&mut Camera, handle).map(|word| unsafe { value.write(word) }))
}
/// # Safety
///
/// `words` holds seven writable words.
#[no_mangle]
unsafe extern "C" fn xm1_serial_status(handle: u32, words: *mut [u32; 7]) -> i32 {
    status(table().status(&mut Camera, handle).map(|read| unsafe { words.write(read) }))
}

#[cfg(feature = "exchange")]
mod exchange {
    use super::{status, table, Camera};
    use crate::port::{exchange::{Buffers, End, Exchanges}, DmaKind, DmaStatus, Transfer, Word};

    #[repr(C)]
    struct Completion { channel: u32, handler: Option<unsafe extern "C" fn()> }
    extern "C" {
        fn xm1_serial_dma_program(channel: u32, transfer: *const Transfer) -> i32;
        fn xm1_serial_dma_start(channel: u32, completion: *const Completion) -> i32;
        fn xm1_serial_dma_finish(channel: u32) -> i32;
    }
    impl Exchanges for Camera {
        fn dma_program(&mut self, channel: &Word, transfer: &Transfer) -> DmaStatus { DmaStatus(unsafe { xm1_serial_dma_program(channel.get(), transfer) }) }
        fn dma_start(&mut self, kind: DmaKind, channel: &Word) -> DmaStatus {
            static TRANSMITTED: Completion = Completion { channel: 2, handler: None };
            static RECEIVED: Completion = Completion { channel: 3, handler: Some(ended) };
            let completion = match kind { DmaKind::Transmit => &TRANSMITTED, DmaKind::Receive => &RECEIVED };
            DmaStatus(unsafe { xm1_serial_dma_start(channel.get(), completion) })
        }
        fn dma_finish(&mut self, channel: &Word) { unsafe { xm1_serial_dma_finish(channel.get()) }; }
    }

    unsafe extern "C" fn ended() {
        let Some(End(end)) = table().end_exchange(&mut Camera) else { return };
        // SAFETY: `xm1_serial_exchange`'s caller gave a function without arguments.
        let end: extern "C" fn() = unsafe { core::mem::transmute(end) };
        end()
    }

    /// # Safety
    ///
    /// Both buffers hold `bytes` bytes, lie outside the data cache, and stay until `end` is called from an interrupt.
    #[no_mangle]
    unsafe extern "C" fn xm1_serial_exchange(handle: u32, sent: u32, received: u32, bytes: u32, end: u32) -> i32 {
        status(table().exchange(&mut Camera, handle, Buffers { sent, received, bytes }, End(end)))
    }
}
