#![cfg_attr(not(feature = "k7a"), allow(unused_variables, unused_mut, unused_assignments))]
use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};
use crate::layout::{DomainId, DomainWords, GuestAddress, KernelContext, Task, TaskFlags};

#[derive(Clone, Copy)]
struct TaskHandle { domain: DomainId, number: i16 }

impl TaskHandle {
    #[inline(always)]
    fn parse(raw: u32) -> Option<Self> {
        Some(Self { domain: DomainId::from_word(raw >> 16)?, number: raw as i16 })
    }
}

#[derive(Clone, Copy)]
enum Request { Activate, CancelActivation, Wake, CancelWake }

#[derive(Clone, Copy)]
enum Invocation { Task, Handler }

const WORDS: DomainWords = crate::DOMAIN.words();

extern "C" {
    fn s3b_prepare(context: KernelContext, task: Task) -> u32;
    fn s3b_release_wait(context: KernelContext, task: Task) -> u32;
    fn s3b_notify(id: u32) -> u32;
    fn s3b_switch(reason: i32);
}

#[inline(always)]
unsafe fn word(at: u32) -> u32 { read_volatile(at as *const u32) }
#[inline(always)]
unsafe fn byte(at: u32) -> u8 { read_volatile(at as *const u8) }
#[inline(always)]
unsafe fn irq<const MASK: bool>() {
    let status: u32;
    asm!("mrs {status}, cpsr", status = out(reg) status, options(nostack, preserves_flags));
    let status = if MASK { status | 0x80 } else { status & !0x80 };
    asm!("msr CPSR_fc, {status}", status = in(reg) status, options(nostack));
}

#[cfg_attr(feature = "component", inline(never))]
#[cfg_attr(not(feature = "component"), inline(always))]
unsafe fn service(raw: u32, request: Request, invocation: Invocation) -> i32 {
    let handler = matches!(invocation, Invocation::Handler);
    let status: u32;
    asm!("mrs {status}, cpsr", status = out(reg) status, options(nostack, preserves_flags));
    if (word(WORDS.handler_context.0) != 0) != handler || status & 0x80 != 0 { return -25; }
    let Some(handle) = TaskHandle::parse(raw) else { return -18; };
    let context = match handle.domain {
        DomainId::Own => word(WORDS.current_context.0),
        DomainId::A => WORDS.contexts.0,
        DomainId::B => WORDS.contexts.0 + KernelContext::SIZE,
    };
    let number = handle.number as i32;
    if number < 0 || (handler && number == 0) || number > word(context + 0x48) as i32 { return -18; }
    let task = if number == 0 { word(WORDS.running.0) } else { word(context + 0x44) + (number as u32 - 1) * Task::SIZE };
    if word(word(task + 8) + 0x24) == 0 { return -42; }
    let lock = context + 8;
    loop {
        irq::<true>();
        let acquire: unsafe extern "C" fn(u32) -> i32 = core::mem::transmute(word(context + 0x0c));
        if acquire(lock) == 0 { break; }
        if !handler { irq::<false>(); }
    }
    let mut dispatch = false;
    let state = byte(task + 0x0c);
    let flags = byte(task + 0x0e);
    let bit = match request { Request::Activate | Request::CancelActivation => TaskFlags::QUEUED_ACTIVATION.0, _ => TaskFlags::QUEUED_WAKEUP.0 };
    let mut result = 0;
    let mut outcome = 0;
    let mut requested = 0;
    match request {
        Request::CancelActivation | Request::CancelWake => {
            if (matches!(request, Request::CancelWake) && state == 0) || (task == word(WORDS.running.0) && word(task + 0x30) != 0) {
                result = -41;
            } else {
                result = i32::from(flags & bit != 0);
                write_volatile((task + 0x0e) as *mut u8, flags & !bit);
            }
        }
        Request::Activate | Request::Wake => {
            let wake = matches!(request, Request::Wake);
            if wake && (state == 0 || (!handler && task == word(WORDS.running.0) && word(task + 0x30) != 0)) {
                result = -41;
                outcome = OUTCOME_REFUSED;
            } else if (!wake && state == 0) || (wake && state & 8 != 0) {
                let context = KernelContext(GuestAddress(context));
                let target = Task(GuestAddress(task));
                let skipped = wake && (cfg!(feature = "mutant-skip-release") || lost_wake(handler, task));
                let changed = if skipped { 0 } else if wake { s3b_release_wait(context, target) } else { s3b_prepare(context, target) };
                if wake { outcome = OUTCOME_READIED; }
                if changed != 0 && s3b_notify(word(context.0.0)) != 0 {
                    if !handler { dispatch = true; }
                    else if !(wake && dispatch_request_skipped()) {
                        write_volatile(WORDS.reschedule.0 as *mut u32, 1);
                        if wake { requested = DISPATCH; }
                    }
                }
            } else if flags & bit != 0 {
                result = -43;
                if wake { outcome = OUTCOME_REFUSED; }
            } else if !(wake && !handler && queued_wakeup_skipped()) {
                write_volatile((task + 0x0e) as *mut u8, flags | bit);
                if wake { outcome = OUTCOME_QUEUED; }
            }
        }
    }
    note!(task, slot(request, invocation), outcome, requested | if handle.domain == crate::k7a::PEER_DOMAIN { crate::k7a::PEER } else { 0 });
    let release: unsafe extern "C" fn(u32) = core::mem::transmute(word(context + 0x10));
    release(lock);
    if dispatch { s3b_switch(if matches!(request, Request::Activate) { -7 } else { -19 }); }
    irq::<false>();
    result
}

/// The root-table slot offset of the entry a request and invocation name.
#[inline(always)]
const fn slot(request: Request, invocation: Invocation) -> u32 {
    match (request, invocation) {
        (Request::Activate, Invocation::Task) => 0x0c,
        (Request::Activate, Invocation::Handler) => 0x08,
        (Request::CancelActivation, _) => 0x10,
        (Request::Wake, Invocation::Task) => 0x2c,
        (Request::Wake, Invocation::Handler) => 0x30,
        (Request::CancelWake, _) => 0x34,
    }
}

#[cfg(feature = "k7a")]
use crate::k7a::{DISPATCH, OUTCOME_QUEUED, OUTCOME_READIED, OUTCOME_REFUSED};
// Outside the K7a build `note!` drops its arguments, so these values reach no code.
#[cfg(not(feature = "k7a"))]
const DISPATCH: u32 = 0;
#[cfg(not(feature = "k7a"))]
const OUTCOME_QUEUED: u32 = 0;
#[cfg(not(feature = "k7a"))]
const OUTCOME_READIED: u32 = 0;
#[cfg(not(feature = "k7a"))]
const OUTCOME_REFUSED: u32 = 0;

/// Whether the lost-wake control skips this task-context release of the sleeper at `task`.
#[inline(always)]
fn lost_wake(handler: bool, task: u32) -> bool {
    #[cfg(feature = "lost-wake-control")]
    return !handler && crate::k7a::lost_wake(task);
    #[cfg(not(feature = "lost-wake-control"))]
    false
}

/// Whether the lost-queued control leaves this task-context wake's queued-wakeup bit clear; each one counts.
#[inline(always)]
fn queued_wakeup_skipped() -> bool {
    #[cfg(feature = "lost-queued-control")]
    { crate::k7a::control(); return true; }
    #[cfg(not(feature = "lost-queued-control"))]
    false
}

/// Whether the no-dispatch-request control omits this `+0x30` delayed-dispatch store; each one counts.
#[inline(always)]
fn dispatch_request_skipped() -> bool {
    #[cfg(feature = "no-dispatch-request-control")]
    { crate::k7a::control(); return true; }
    #[cfg(not(feature = "no-dispatch-request-control"))]
    false
}

macro_rules! entry {
    ($name:ident, $section:literal, $handler:ident, $request:ident) => {
        #[no_mangle]
        #[link_section = $section]
        pub unsafe extern "C" fn $name(handle: u32) -> i32 { service(handle, Request::$request, Invocation::$handler) }
    };
}
entry!(xm1_s3b_interrupt_activate, ".text.s3b_interrupt_activate", Handler, Activate);
entry!(xm1_s3b_activate, ".text.s3b_activate", Task, Activate);
entry!(xm1_s3b_cancel_activation, ".text.s3b_cancel_activation", Task, CancelActivation);
entry!(xm1_s3b_wake, ".text.s3b_wake", Task, Wake);
entry!(xm1_s3b_interrupt_wake, ".text.s3b_interrupt_wake", Handler, Wake);
entry!(xm1_s3b_cancel_wake, ".text.s3b_cancel_wake", Task, CancelWake);
