#![no_std]

use core::ptr::{addr_of, read_volatile, with_exposed_provenance};
use core::sync::atomic::{AtomicI32, AtomicU32, Ordering};

#[repr(transparent)]
struct PeriodTicks(u32);
#[repr(transparent)]
struct Mode(i32);
#[repr(transparent)]
struct CallbackPc(u32);
#[repr(transparent)]
struct TokenOutput(*mut i32);
#[repr(transparent)]
struct RegistrationStatus(i32);
#[repr(transparent)]
struct ClockTick(u32);

#[repr(u32)]
enum Publication {
    Empty = 0,
    Intent = 1,
    Returned = 2,
}

#[repr(C, align(32))]
struct RegistrationRecord {
    publication: AtomicU32,
    version: u32,
    call_site: u32,
    status: AtomicI32,
    token: AtomicI32,
    entered: AtomicU32,
    returned: AtomicU32,
    reserved: u32,
}

const _: () = assert!(core::mem::size_of::<RegistrationRecord>() == 32);

#[no_mangle]
#[link_section = ".data.registration"]
static XM1_ROOT_REGISTRATION: RegistrationRecord = RegistrationRecord {
    publication: AtomicU32::new(Publication::Empty as u32),
    version: 1,
    call_site: 0x69d298,
    status: AtomicI32::new(0),
    token: AtomicI32::new(0),
    entered: AtomicU32::new(0),
    returned: AtomicU32::new(0),
    reserved: 0,
};

#[cfg(xm1_owned_registration)]
use xm1_rtos_cyclic_app::stage_app::xm1_app_register_callback;

#[cfg(not(xm1_owned_registration))]
extern "C" {
    fn xm1_app_register_callback(
        period: PeriodTicks,
        mode: Mode,
        callback: CallbackPc,
        token: TokenOutput,
    ) -> RegistrationStatus;
}

fn tick() -> ClockTick {
    // SAFETY: loader A publishes the aligned tick word before Root104 starts.
    ClockTick(unsafe { read_volatile(0x400c_0800 as *const u32) })
}

#[no_mangle]
#[link_section = ".text.entry"]
unsafe extern "C" fn xm1_record_root_registration(
    period: PeriodTicks,
    mode: Mode,
    callback: CallbackPc,
    token: TokenOutput,
) -> RegistrationStatus {
    let address = addr_of!(XM1_ROOT_REGISTRATION).expose_provenance() | 0x4000_0000;
    // SAFETY: the stock-first bank owns this aligned single-writer record in both DRAM views.
    let record = unsafe { &*with_exposed_provenance::<RegistrationRecord>(address) };
    record.entered.store(tick().0, Ordering::Relaxed);
    record.publication.store(Publication::Intent as u32, Ordering::Release);
    let token_word = token.0;
    #[cfg(xm1_owned_registration)]
    let status = RegistrationStatus(xm1_app_register_callback(period.0, mode.0, callback.0, token_word));
    // SAFETY: the sole caller at 0x69d298 supplies the stock argument words and output address.
    #[cfg(not(xm1_owned_registration))]
    let status = unsafe { xm1_app_register_callback(period, mode, callback, token) };
    let returned = tick();
    record.token.store(unsafe { read_volatile(token_word) }, Ordering::Relaxed);
    record.status.store(status.0, Ordering::Relaxed);
    record.returned.store(returned.0, Ordering::Relaxed);
    record.publication.store(Publication::Returned as u32, Ordering::Release);
    status
}

#[cfg(not(xm1_owned_registration))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop { core::hint::spin_loop(); }
}
