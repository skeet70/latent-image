use super::*;

struct Native;

fn cell_pointer<T>(cell: Cell<T>) -> *mut core::sync::atomic::AtomicU32 {
    unsafe { core::ptr::addr_of!(XM1_DECODER_STATE).cast::<u8>().add(cell.offset.0).cast_mut().cast() }
}

#[repr(u32)]
enum Routing { Decoder = 0x410 }
#[repr(u32)]
enum Owner { Decoder = 0x21 }
#[repr(u32)]
enum Clock { Decoder = 0x29 }
#[repr(u32)]
enum Interrupt { Decoder = 0x62 }

extern "C" {
    fn xm1_decoder_current_task() -> u32;
    fn xm1_decoder_take(resource: Resource, timeout: u32) -> ServiceStatus;
    fn xm1_decoder_give(resource: Resource) -> ServiceStatus;
    fn xm1_decoder_route(stage: Routing, owner: Owner, level: RouteLevel) -> ServiceStatus;
    fn xm1_decoder_clock_take(resource: Clock, handle: *mut u32) -> ServiceStatus;
    fn xm1_decoder_clock_give(handle: u32) -> ServiceStatus;
    fn xm1_decoder_irq_attach(source: Interrupt, handler: unsafe extern "C" fn(), handle: *mut u32) -> ServiceStatus;
    fn xm1_decoder_irq_detach(handle: u32) -> ServiceStatus;
    fn xm1_decoder_marker(marker: Marker);
    fn xm1_decoder_progress_entry();
    fn xm1_decoder_complete_entry();
}

impl Bus for Native {
    fn read(&mut self, register: engine::Register) -> u32 { engine::VolatileBus.read(register) }
    fn write(&mut self, register: engine::Register, value: u32) { engine::VolatileBus.write(register, value); }
}

impl Port for Native {
    fn load<T: Word>(&mut self, cell: Cell<T>) -> T {
        T::decode(unsafe { (*cell_pointer(cell)).load(core::sync::atomic::Ordering::Relaxed) })
    }
    fn store<T: Word>(&mut self, cell: Cell<T>, value: T) {
        unsafe { (*cell_pointer(cell)).store(value.encode(), core::sync::atomic::Ordering::Relaxed); }
    }
    fn word(&mut self, address: Address) -> u32 { unsafe { core::ptr::read_volatile(address.0 as *const u32) } }
    fn byte(&mut self, address: Address) -> u8 { unsafe { core::ptr::read_volatile(address.0 as *const u8) } }
    fn task(&mut self) -> Task { Task(unsafe { xm1_decoder_current_task() }) }
    fn take(&mut self, resource: Resource, wait: Wait) -> ServiceStatus { unsafe { xm1_decoder_take(resource, wait.0) } }
    fn give(&mut self, resource: Resource) -> ServiceStatus { unsafe { xm1_decoder_give(resource) } }
    fn route(&mut self, level: RouteLevel) -> ServiceStatus { unsafe { xm1_decoder_route(Routing::Decoder, Owner::Decoder, level) } }
    fn reserve_clock(&mut self) -> ServiceStatus { unsafe { xm1_decoder_clock_take(Clock::Decoder, cell_pointer(CLOCK).cast()) } }
    fn release_clock(&mut self, handle: Handle) -> ServiceStatus { unsafe { xm1_decoder_clock_give(handle.0) } }
    #[cfg_attr(not(decoder_standalone), inline(always))]
    fn attach(&mut self, callback: Callback) -> ServiceStatus {
        let handler: unsafe extern "C" fn() = match callback { Callback::Progress => xm1_decoder_progress_entry, Callback::Final => xm1_decoder_complete_entry };
        unsafe { xm1_decoder_irq_attach(Interrupt::Decoder, handler, cell_pointer(IRQ).cast()) }
    }
    fn detach(&mut self, handle: Handle) -> ServiceStatus { unsafe { xm1_decoder_irq_detach(handle.0) } }
    fn marker(&mut self, marker: Marker) { unsafe { xm1_decoder_marker(marker); } }
}

fn retain_refusal<E>(result: Result<(), E>) {
    if result.is_err() { loop { core::hint::spin_loop(); } }
}

// The retained IRQ dispatcher can enter with SP mod8 equal to4.
core::arch::global_asm!(
    ".syntax unified
    .arm
    .section .decoder.progress,\"ax\",%progbits
    .p2align 2
    .global xm1_decoder_progress
    .type xm1_decoder_progress,%function
    xm1_decoder_progress:
        push {{r4,lr}}
        mov r4,sp
        bic sp,sp,#7
        bl {progress}
        mov sp,r4
        pop {{r4,pc}}
    .size xm1_decoder_progress,.-xm1_decoder_progress
    .section .decoder.complete,\"ax\",%progbits
    .p2align 2
    .global xm1_decoder_complete
    .type xm1_decoder_complete,%function
    xm1_decoder_complete:
        push {{r4,lr}}
        mov r4,sp
        bic sp,sp,#7
        bl {complete}
        mov sp,r4
        pop {{r4,pc}}
    .size xm1_decoder_complete,.-xm1_decoder_complete",
    progress = sym progress_callback,
    complete = sym complete_callback,
);

extern "C" {
    pub fn xm1_decoder_progress();
    pub fn xm1_decoder_complete();
}

#[inline(always)]
fn dispatch_irq(callback: impl FnOnce(&mut Decoder<Native>) -> Result<(), DecoderFailure>) {
    let mut decoder = Decoder::new(Native);
    let stage = decoder.port.load(STAGE);
    match stage {
        Stage::Complete | Stage::Quarantined => decoder.acknowledge_quarantined_irq(),
        Stage::Streaming => {
            if callback(&mut decoder).is_err() { decoder.quarantine(); }
        }
        Stage::Idle | Stage::Legacy => retain_refusal(callback(&mut decoder)),
    }
}

unsafe extern "C" fn progress_callback() { dispatch_irq(Decoder::progress); }
unsafe extern "C" fn complete_callback() { dispatch_irq(Decoder::complete); }

#[no_mangle]
#[link_section = ".decoder.init"]
pub unsafe extern "C" fn xm1_decoder_init(destination: u32, staging: u32) {
    retain_refusal(Decoder::new(Native).init(Destination(destination), Source(staging), Budget(None)));
}

#[no_mangle]
#[link_section = ".decoder.finish"]
pub unsafe extern "C" fn xm1_decoder_finish() { retain_refusal(Decoder::new(Native).finish(Budget(None))); }

#[no_mangle]
#[link_section = ".decoder.feed"]
pub unsafe extern "C" fn xm1_decoder_feed(loaded: u32) { retain_refusal(Decoder::new(Native).feed(Bytes(loaded), Budget(None))); }

/// # Safety
/// Task60 is the sole caller on core 0. Keep both mappings reserved until reset on failure.
#[inline(never)]
pub unsafe fn task60_init(destination: Destination, staging: Source, remaining: &dyn Fn() -> Option<RemainingCounts>) -> Result<(), DecoderFailure> {
    let mut decoder = Decoder::new(Native);
    decoder.init(destination, staging, Budget(Some(remaining))).inspect_err(|_| decoder.quarantine())
}

/// # Safety
/// `loaded` is a completed prefix of the current Task60 staging mapping.
pub unsafe fn task60_feed(loaded: u32, image: ImageExtent, remaining: &dyn Fn() -> Option<RemainingCounts>) -> Result<(), DecoderFailure> {
    let mut decoder = Decoder::new(Native);
    match decoder.port.load(STAGE) {
        Stage::Complete => Ok(()),
        Stage::Streaming => decoder.admit(Bytes(loaded), image).and_then(|()| decoder.feed(Bytes(loaded), Budget(Some(remaining)))).inspect_err(|_| decoder.quarantine()),
        _ => Err(DecoderFailure::Unproved),
    }
}

/// # Safety
/// Task60 has completed the NAND read of the current decoder session.
#[inline(never)]
pub unsafe fn task60_finish(remaining: &dyn Fn() -> Option<RemainingCounts>) -> Result<(), DecoderFailure> {
    let mut decoder = Decoder::new(Native);
    decoder.finish(Budget(Some(remaining))).inspect_err(|_| decoder.quarantine())
}

/// # Safety
/// Task60 still owns the failed session's mappings.
pub unsafe fn task60_quarantine() { Decoder::new(Native).quarantine(); }

#[cfg(all(target_arch = "arm", decoder_standalone))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { loop { core::hint::spin_loop(); } }
