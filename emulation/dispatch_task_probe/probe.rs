#![no_std]

mod record;

use core::arch::asm;
use core::ptr::read_volatile;
use core::sync::atomic::{AtomicU32, Ordering};
use record::{Phase, Sample, SERVICE};
use xm1_rtos_own_first::{layout::{DomainId, TaskSlot}, task_id, Domain, GuestAddress, Task};

#[cfg(dispatch_journal)]
use core::ptr::{addr_of_mut, write_volatile};
#[cfg(dispatch_journal)]
use record::Record;

const DOMAIN: Domain = Domain::A;
const CORE_ID: u32 = 0x4003;
const IRQ_ENABLED_ARM_SVC_MASK: u32 = (1 << 24) | (1 << 9) | (1 << 7) | (1 << 5) | 0x1f;
const ROOTS: GuestAddress = GuestAddress(0x0096_bd20);
const ROOT_A: GuestAddress = GuestAddress(0x4004_dae0);
const ROOT_B: GuestAddress = GuestAddress(0x400d_daa0);
const TICK: GuestAddress = GuestAddress(0x400c_0800);
const QUERY_STACK_BYTES: u32 = 36;
const TASK: u32 = if cfg!(dispatch_refuse) { 2 } else { 1 };
const UNCACHED: usize = 0x4000_0000;

#[repr(u32)]
enum Claim { Fresh, Taken, Sealed }

#[no_mangle]
static DISPATCH_TASK_CLAIM: AtomicU32 = AtomicU32::new(Claim::Fresh as u32);

#[cfg(dispatch_journal)]
#[no_mangle]
static mut DISPATCH_TASK_RECORD: Record = Record::EMPTY;

#[repr(C)]
pub struct Registers {
    r: [u32; 13],
    lr: u32,
}

fn gate() -> &'static AtomicU32 {
    let uncached = (&DISPATCH_TASK_CLAIM as *const AtomicU32 as usize | UNCACHED) as *const AtomicU32;
    unsafe { &*uncached }
}

fn claim() -> bool {
    let gate = gate();
    match gate.compare_exchange_weak(Claim::Fresh as u32, Claim::Taken as u32, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => true,
        Err(value) => {
            if value == Claim::Fresh as u32 { gate.store(Claim::Sealed as u32, Ordering::Release); }
            false
        }
    }
}

fn load(address: GuestAddress) -> u32 {
    unsafe { read_volatile(address.0 as *const u32) }
}

#[inline(always)]
fn sample() -> Option<Sample> {
    let (cp14, cpsr, sp): (u32, u32, u32);
    unsafe {
        asm!("mrc p14, 0, {core}, c2, c0, 0", "mrs {cpsr}, cpsr", "mov {sp}, sp",
            core = out(reg) cp14, cpsr = out(reg) cpsr, sp = out(reg) sp, options(nomem, nostack, preserves_flags));
    }
    if cp14 != CORE_ID || cpsr & IRQ_ENABLED_ARM_SVC_MASK != 0x13 { return None; }
    let words = DOMAIN.words();
    let context = load(words.handler_context);
    if context != 0 { return None; }
    let node = Task(GuestAddress(load(words.running)));
    let slot = TaskSlot::new(TASK)?;
    if node != words.task(slot) || load(node.domain()) != DomainId::A.word() { return None; }
    let creation = words.task_definition(slot);
    if load(node.definition()) != creation.0.0 || load(creation.slot()) != slot.get() || load(creation.exists()) != 1 {
        return None;
    }
    let stack = GuestAddress(load(creation.stack())).physical();
    let stack_bytes = load(creation.stack_size());
    let end = stack.checked_add(stack_bytes)?;
    let physical_sp = GuestAddress(sp).physical();
    if stack_bytes == 0 || end > 0x2000_0000 || physical_sp > end || physical_sp & 7 != 0
        || physical_sp.checked_sub(QUERY_STACK_BYTES)? < stack {
        return None;
    }
    let tick = load(TICK);
    if load(words.running) != node.0.0 || load(words.handler_context) != context { return None; }
    Some(Sample { tick, cpsr, context, node: node.0.0, creation: creation.0.0, stack, stack_bytes, sp, task: slot.get() })
}

fn stock_roots() -> bool {
    load(ROOTS) == ROOT_A.0 && load(ROOTS.offset(4)) == ROOT_B.0 && load(ROOT_A.offset(0x1618)) == 0x412bc
        && load(ROOT_A.offset(0x16c)) == 0x4118c && load(ROOT_B.offset(0x16c)) == 0xd118c
}

#[cfg(dispatch_journal)]
fn record() -> *mut Record {
    (addr_of_mut!(DISPATCH_TASK_RECORD) as usize | UNCACHED) as *mut Record
}

#[inline(never)]
#[no_mangle]
pub extern "C" fn dispatch_task_observe(registers: *const Registers) {
    if !claim() { return; }
    let Some(before) = sample().filter(|_| stock_roots()) else {
        finish(Phase::Refused);
        return;
    };
    let owned = task_id(DOMAIN.words().task_table, GuestAddress(before.node)).0;
    if owned != before.task || gate().load(Ordering::Acquire) != Claim::Taken as u32 {
        finish(Phase::Refused);
        return;
    }
    #[cfg(dispatch_journal)]
    unsafe {
        let out = record();
        write_volatile(addr_of_mut!((*out).core), CORE_ID);
        write_volatile(addr_of_mut!((*out).dispatcher), read_volatile(&raw const (*registers).r[0]));
        write_volatile(addr_of_mut!((*out).caller), read_volatile(&raw const (*registers).lr));
        write_volatile(addr_of_mut!((*out).owned_id), owned);
        write_volatile(addr_of_mut!((*out).before), before);
        (*out).phase.store(Phase::Attempted as u32, Ordering::Release);
    }
    #[cfg(not(dispatch_journal))]
    let _ = registers;
    let query: unsafe extern "C" fn() -> u32 = unsafe { core::mem::transmute(SERVICE as usize) };
    let returned = unsafe { query() };
    let after = sample().filter(|_| stock_roots());
    let matches = after.is_some_and(|after| before.same_task(after) && returned == owned && returned != 0);
    #[cfg(dispatch_journal)]
    unsafe {
        let out = record();
        write_volatile(addr_of_mut!((*out).returned_id), returned);
        write_volatile(addr_of_mut!((*out).after), after.unwrap_or(Sample::EMPTY));
    }
    finish(if matches { Phase::Returned } else { Phase::InvalidReturn });
}

fn finish(phase: Phase) {
    #[cfg(dispatch_journal)]
    unsafe { (*record()).phase.store(phase as u32, Ordering::Release) };
    #[cfg(not(dispatch_journal))]
    gate().store(0x10 | phase as u32, Ordering::Release);
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { loop {} }
