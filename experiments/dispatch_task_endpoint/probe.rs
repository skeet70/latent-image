#![no_std]

mod context;
#[allow(dead_code)]
mod record;
mod transition;

use context::{Context, Cpu};
use core::arch::asm;
use core::ptr::{addr_of, addr_of_mut, read_volatile};
use record::{Attempt, Dispatch, Record, SERVICE, TaskResult};
use transition::{Claim, observe_claimed};
use xm1_rtos_own_first::GuestAddress;

const UNCACHED: usize = 0x4000_0000;
#[no_mangle]
static DTA2_CLAIM: Claim = Claim::fresh();

#[no_mangle]
static mut DTA2_RECORD: Record = Record::empty(Attempt::QUALIFICATION);

#[repr(C)]
pub struct SavedCall {
    general: [u32; 13],
    lr: u32,
}

struct Arm;

impl Cpu for Arm {
    #[inline(always)]
    fn status(&self) -> u32 {
        let value;
        unsafe { asm!("mrs {value}, cpsr", value = out(reg) value, options(nomem, nostack, preserves_flags)); }
        value
    }

    #[inline(always)]
    fn core(&self) -> u32 {
        let value;
        unsafe { asm!("mrc p14, 0, {value}, c2, c0, 0", value = out(reg) value, options(nomem, nostack, preserves_flags)); }
        value
    }

    #[inline(always)]
    fn stack_pointer(&self) -> u32 {
        let value;
        unsafe { asm!("mov {value}, sp", value = out(reg) value, options(nomem, nostack, preserves_flags)); }
        value
    }

    #[inline(always)]
    fn load(&self, address: GuestAddress) -> u32 {
        unsafe { read_volatile(address.0 as *const u32) }
    }

    fn current_task_query(&mut self) -> TaskResult {
        let query: unsafe extern "C" fn() -> u32 = unsafe { core::mem::transmute(SERVICE as usize) };
        TaskResult(unsafe { query() })
    }

}

/// The assembly gate has admitted and claimed this Observe trampoline frame.
#[no_mangle]
pub unsafe extern "C" fn dispatch_task_endpoint_observe_claimed(saved: *const SavedCall) {
    let words = saved.cast::<u32>();
    let caller = unsafe { read_volatile(addr_of!((*saved).lr)) };
    let args = unsafe { [words.read_volatile(), words.add(1).read_volatile(), words.add(2).read_volatile(), words.add(3).read_volatile()] };
    let entry_sp = saved.addr() as u32 + core::mem::size_of::<SavedCall>() as u32;
    let record = (addr_of_mut!(DTA2_RECORD) as usize | UNCACHED) as *mut Record;
    unsafe { observe_claimed(&mut Context(Arm), record, Attempt::QUALIFICATION, Dispatch { caller, entry_sp, args }) };
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { asm!("udf #0", options(noreturn)); }
}
