//! K8: loader A's eight cyclic entries over K1's timer and stock S1, each a branch at its stock address to a body in
//! the fixed bank (`k8-a.ld`). Start and stop share one body, as do create and delete; their entries pass the
//! selector in r1 or r2. Each entry keeps stock behaviour, including each entry's lock-retry form, except that create
//! and delete refuse an id whose low half is outside 1..=64 (-18 and 0, without a write), where stock indexes outside
//! the table. Every call counts into `xm1_trace_wire::cyclic_progress`.

use core::arch::{asm, global_asm};
use core::ptr::{read_volatile, write_volatile};
use crate::layout::{CyclicConfig, CyclicControl, CyclicSlot, Domain, DomainWords, GuestAddress, KernelContext};
use xm1_trace_wire::cyclic_progress as page;

const WORDS: DomainWords = Domain::A.words();
const HANDLER_CONTEXT: u32 = WORDS.handler_context.0;
const CURRENT_CONTEXT: u32 = WORDS.current_context.0;
const CONTEXTS: u32 = WORDS.contexts.0;
const TICK: u32 = WORDS.tick_now.0;
const CONFIGS: u32 = WORDS.cyclic_configs.0;
const CONTROLS: u32 = WORDS.cyclic_controls.0;
/// The word holding the kernel configuration record's address.
const CONFIGURATION_POINTER: u32 = 0x4005_46d4;
/// Loader A's cyclic count.
const COUNT_WORD: u32 = 0x0004_dacc;
const EXPIRE_ENTRY: u32 = 0x4beb0;

const CONTEXT_BYTES: u32 = KernelContext::SIZE;
const RECORD_BYTES: u32 = CyclicControl::SIZE;
const _: () = assert!(CyclicConfig::SIZE == RECORD_BYTES && CyclicSlot::COUNT == 64);
const _: () = assert!(RECORD_BYTES == 2 * page::ROW_BYTES);

const ORIGIN: KernelContext = KernelContext(GuestAddress(0));
const LOCK: u32 = ORIGIN.scheduler_lock().0 .0;
const ACQUIRE: u32 = ORIGIN.scheduler_lock().acquire().0;
const RELEASE: u32 = ORIGIN.scheduler_lock().release().0;
const TICK_POINTER: u32 = ORIGIN.tick_now().0;
const CYCLICS: u32 = ORIGIN.cyclics().0;
const CYCLIC_COUNT: u32 = ORIGIN.cyclic_count().0;
const CALLBACK: u32 = ORIGIN.cyclic_callback().0;

const CONFIG: u32 = CyclicControl(GuestAddress(0)).config().0;
const ACTIVE: u32 = CyclicControl(GuestAddress(0)).active().0;
const EXPIRY: u32 = CyclicControl(GuestAddress(0)).expiry().0;
const TIMER: u32 = CyclicControl(GuestAddress(0)).timer().0;
const ARGUMENT: u32 = CyclicConfig(GuestAddress(0)).argument().0;
const HANDLER: u32 = CyclicConfig(GuestAddress(0)).handler().0;
const PERIOD: u32 = CyclicConfig(GuestAddress(0)).period().0;
const PHASE: u32 = CyclicConfig(GuestAddress(0)).phase().0;
const EXISTS: u32 = CyclicConfig(GuestAddress(0)).exists().0;
const _: () = assert!(LOCK == 0x08 && ACQUIRE == 0x0c && RELEASE == 0x10 && CALLBACK == 0x80);
const _: () = assert!(TIMER == 0x0c && EXISTS == 0x14 && CyclicConfig::START == 0x02);

const CONTEXT: i32 = -25;
const INVALID_ID: i32 = -18;
const EXISTS_ALREADY: i32 = -41;
const NOT_CREATED: i32 = -42;

extern "C" {
    /// K1's insert and remove at their stock addresses (`k8-a.ld`).
    fn k8_timer_insert(context: u32, entry: u32, expiry: u32);
    fn k8_timer_remove(context: u32, entry: u32);
}

#[inline(always)]
fn read(address: u32) -> u32 {
    unsafe { read_volatile(address as *const u32) }
}

#[inline(always)]
fn write(address: u32, value: u32) {
    unsafe { write_volatile(address as *mut u32, value) }
}

#[inline(always)]
fn irq_masked() -> bool {
    let cpsr: u32;
    unsafe { asm!("mrs {}, cpsr", out(reg) cpsr, options(nomem, nostack, preserves_flags)) };
    cpsr & 0x80 != 0
}

#[inline(always)]
fn irq_set() {
    unsafe { asm!("mrs {t}, cpsr", "orr {t}, {t}, #0x80", "msr cpsr_c, {t}", t = out(reg) _, options(nostack)) };
}

#[inline(always)]
fn irq_clear() {
    unsafe { asm!("mrs {t}, cpsr", "bic {t}, {t}, #0x80", "msr cpsr_c, {t}", t = out(reg) _, options(nostack)) };
}

/// Sets I and F and returns their previous bits, as stock's mask `0x42560` does.
#[inline(always)]
fn mask() -> u32 {
    let old: u32;
    unsafe {
        asm!("mrs {o}, cpsr", "orr {t}, {o}, #0xc0", "msr cpsr_c, {t}", o = out(reg) old, t = out(reg) _, options(nostack))
    };
    old & 0xc0
}

#[inline(always)]
fn restore(saved: u32) {
    unsafe {
        asm!("mrs {t}, cpsr", "bic {t}, {t}, #0xc0", "orr {t}, {t}, {s}", "msr cpsr_c, {t}", s = in(reg) saved, t = out(reg) _,
            options(nostack))
    };
}

#[inline(always)]
fn acquire(context: u32) -> bool {
    let method: extern "C" fn(u32) -> i32 = unsafe { core::mem::transmute(read(context + ACQUIRE)) };
    method(context + LOCK) == 0
}

#[inline(always)]
fn release(context: u32) {
    let method: extern "C" fn(u32) -> i32 = unsafe { core::mem::transmute(read(context + RELEASE)) };
    let _ = method(context + LOCK);
}

const PAGE: u32 = page::ALIAS | page::BASE;

/// Adds one to the byte at `shift` of the page word at `offset`.
#[inline(always)]
fn bump(offset: u32, shift: u32) {
    let at = (PAGE + offset + shift / 8) as *mut u8;
    unsafe { write_volatile(at, read_volatile(at).wrapping_add(1)) };
}

#[inline(always)]
fn add(offset: u32) {
    write(PAGE + offset, read(PAGE + offset).wrapping_add(1));
}

/// The page address of the row of the domain-A control at `control`, if it has one.
#[inline(always)]
fn row(control: u32) -> Option<u32> {
    let offset = control.wrapping_sub(CONTROLS + (page::FIRST_ROW_SLOT - 1) * RECORD_BYTES);
    if offset < page::ROW_COUNT * RECORD_BYTES {
        Some(PAGE + page::ROWS + offset / (RECORD_BYTES / page::ROW_BYTES))
    } else {
        None
    }
}

/// Records a create, delete, start or stop (`op`, with `ROW_REFUSED` when refused) of the domain-A control at
/// `control` in its row.
#[inline(always)]
fn note(control: u32, op: u32) {
    if let Some(at) = row(control) {
        let active = if read(control + ACTIVE) != 0 { page::ROW_ACTIVE } else { 0 };
        write(at + page::ROW_OP, op | active | read(TICK) << page::ROW_TICK_SHIFT);
    }
}

/// Counts a refused call under `call`'s byte.
#[inline(always)]
fn refused(call: u32, code: i32) {
    bump(page::REFUSALS, call);
    write(PAGE + page::LAST_REFUSAL, code as u32);
}

/// Counts one examined call of a control variant and returns the count before it.
#[cfg(any(feature = "lost-expiry-control", feature = "left-stopped-control"))]
#[inline(always)]
fn control() -> u32 {
    let count = read(PAGE + page::CONTROL);
    write(PAGE + page::CONTROL, count.wrapping_add(1));
    count
}

/// The lost-expiry control's slot and the expiries of it that re-arm before the one that does not.
#[cfg(feature = "lost-expiry-control")]
const LOST_EXPIRY: (u32, u32) = (64, 20);

#[cfg(feature = "lost-expiry-control")]
#[inline(always)]
fn rearm(control: u32) -> bool {
    control != CONTROLS + (LOST_EXPIRY.0 - 1) * RECORD_BYTES || self::control() != LOST_EXPIRY.1
}

#[cfg(feature = "mutant-skip-rearm")]
#[inline(always)]
fn rearm(_: u32) -> bool {
    false
}

#[cfg(not(any(feature = "lost-expiry-control", feature = "mutant-skip-rearm")))]
#[inline(always)]
fn rearm(_: u32) -> bool {
    true
}

/// The left-stopped control's slot and the starts of it that arm before the one that returns 0 without arming.
#[cfg(feature = "left-stopped-control")]
const LEFT_STOPPED: (u32, u32) = (64, 0);

#[cfg(feature = "left-stopped-control")]
#[inline(always)]
fn arms(control: u32) -> bool {
    control != CONTROLS + (LEFT_STOPPED.0 - 1) * RECORD_BYTES || self::control() != LEFT_STOPPED.1
}

#[cfg(not(feature = "left-stopped-control"))]
#[inline(always)]
fn arms(_: u32) -> bool {
    true
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.k8_configure"]
pub extern "C" fn xm1_k8_configure_body() {
    let configuration = read(CONFIGURATION_POINTER);
    write(configuration + 0x6c, EXPIRE_ENTRY);
    write(configuration + 0x60, CONTROLS);
    write(configuration + 0x64, read(COUNT_WORD));
    bump(page::BOOT, page::BOOT_CONFIGURE);
}

/// Arms the control's timer entry at `expiry` with the context's expiry callback.
#[no_mangle]
#[inline(never)]
#[link_section = ".text.k8_schedule"]
pub extern "C" fn xm1_k8_schedule_body(context: u32, control: u32, expiry: u32) {
    write(control + TIMER + 4, read(context + CALLBACK));
    write(control + TIMER + 8, control);
    unsafe { k8_timer_insert(context, control + TIMER, expiry) };
    write(control + EXPIRY, expiry);
}

/// Counts one expiry of the domain-A control at `control`.
#[no_mangle]
#[inline(never)]
#[link_section = ".text.k8_note_expiry"]
pub extern "C" fn xm1_k8_note_expiry(control: u32) {
    add(page::EXPIRIES);
    match row(control) {
        Some(at) => {
            write(at, read(at).wrapping_add(1));
            write(at + page::ROW_EXPIRY_TICK, read(TICK));
        }
        None => add(page::OTHER_EXPIRIES),
    }
}

/// K1's tick calls this with the domain's scheduler lock held and I set, and expects both on return. The application
/// handler runs with I clear and the lock released.
#[no_mangle]
#[inline(never)]
#[link_section = ".text.k8_expire"]
pub extern "C" fn xm1_k8_expire_body(control: u32) {
    xm1_k8_note_expiry(control);
    let period = read(read(control + CONFIG) + PERIOD);
    let expiry = read(control + EXPIRY);
    if rearm(control) {
        xm1_k8_schedule_body(read(CURRENT_CONTEXT), control, expiry.wrapping_add(period));
    }
    release(read(CURRENT_CONTEXT));
    irq_clear();
    let config = read(control + CONFIG);
    let handler: extern "C" fn(u32) = unsafe { core::mem::transmute(read(config + HANDLER)) };
    handler(read(config + ARGUMENT));
    loop {
        irq_set();
        if acquire(read(CURRENT_CONTEXT)) {
            break;
        }
    }
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.k8_initialize"]
pub extern "C" fn xm1_k8_initialize_body() {
    let mut index = 0;
    while index < read(COUNT_WORD) {
        let config = CONFIGS + index * RECORD_BYTES;
        let control = CONTROLS + index * RECORD_BYTES;
        write(control + CONFIG, config);
        if read(config) & CyclicConfig::START == 0 {
            write(control + ACTIVE, 0);
        } else {
            write(control + ACTIVE, 1);
            xm1_k8_schedule_body(read(CURRENT_CONTEXT), control, read(config + PHASE));
            bump(page::BOOT, page::BOOT_ARMED);
        }
        index += 1;
    }
    bump(page::BOOT, page::BOOT_INITIALIZE);
}

/// Start's and stop's admission: the target context and control, or the refusal code.
#[inline(always)]
fn admit(id: i32) -> Result<(u32, u32), i32> {
    if read(HANDLER_CONTEXT) != 0 || irq_masked() {
        return Err(CONTEXT);
    }
    let class = id >> 16;
    let context = match class {
        1 | 2 => CONTEXTS + (class as u32 - 1) * CONTEXT_BYTES,
        0 => read(CURRENT_CONTEXT),
        _ => return Err(INVALID_ID),
    };
    let index = id as i16 as i32;
    if index <= 0 || index > read(context + CYCLIC_COUNT) as i32 {
        return Err(INVALID_ID);
    }
    let control = read(context + CYCLICS) + (index as u32 - 1) * RECORD_BYTES;
    if read(read(control + CONFIG) + EXISTS) == 0 {
        return Err(NOT_CREATED);
    }
    Ok((context, control))
}

/// Start (`start` 1) and stop (`start` 0). A start arms the entry at the target domain's tick plus the period,
/// removing it first when the control is already active.
#[no_mangle]
#[inline(never)]
#[link_section = ".text.k8_switch"]
pub extern "C" fn xm1_k8_switch(id: i32, start: u32) -> i32 {
    let call = page::CALL_STOP - (start << 3);
    bump(page::CALLS, call);
    let (context, control) = match admit(id) {
        Ok(admitted) => admitted,
        Err(code) => {
            refused(call, code);
            return code;
        }
    };
    loop {
        irq_set();
        if acquire(context) {
            break;
        }
        irq_clear();
    }
    let active = read(control + ACTIVE) != 0;
    if start != 0 {
        if arms(control) {
            if active {
                unsafe { k8_timer_remove(context, control + TIMER) };
            } else {
                write(control + ACTIVE, 1);
            }
            let period = read(read(control + CONFIG) + PERIOD);
            xm1_k8_schedule_body(context, control, read(read(context + TICK_POINTER)).wrapping_add(period));
        }
    } else if active {
        write(control + ACTIVE, 0);
        #[cfg(not(feature = "mutant-stop-keeps-timer"))]
        unsafe {
            k8_timer_remove(context, control + TIMER)
        };
    }
    if context == CONTEXTS {
        note(control, page::OP_STOP - start);
    } else {
        bump(page::HAZARDS, page::HAZARD_PEER);
    }
    release(context);
    irq_clear();
    0
}

/// Create (`create` 1, `request` the creation request) and delete (`create` 0) on the entry domain's own table, by
/// the id's low half.
#[no_mangle]
#[inline(never)]
#[link_section = ".text.k8_records"]
pub extern "C" fn xm1_k8_records(id: u32, request: u32, create: u32) -> i32 {
    let saved = mask();
    bump(page::CALLS, page::CALL_DELETE - (create << 3));
    let slot = id & 0xffff;
    let result = if slot.wrapping_sub(1) >= CyclicSlot::COUNT {
        bump(page::HAZARDS, page::HAZARD_RANGE);
        if create != 0 { INVALID_ID } else { 0 }
    } else {
        let config = CONFIGS + (slot - 1) * RECORD_BYTES;
        let control = CONTROLS + (slot - 1) * RECORD_BYTES;
        let result = if create == 0 {
            let mut offset = 0;
            while offset <= EXISTS {
                write(config + offset, 0);
                offset += 4;
            }
            if read(control + ACTIVE) != 0 {
                bump(page::HAZARDS, page::HAZARD_ACTIVE_DELETE);
            }
            0
        } else if read(config + EXISTS) != 0 {
            refused(page::CALL_CREATE, EXISTS_ALREADY);
            EXISTS_ALREADY
        } else {
            let mut offset = 0;
            while offset < EXISTS {
                write(config + offset, read(request + offset));
                offset += 4;
            }
            write(config + EXISTS, 1);
            if read(config + PERIOD) == 0 {
                bump(page::HAZARDS, page::HAZARD_ZERO_PERIOD);
            }
            0
        };
        note(control, page::OP_DELETE - create | if result != 0 { page::ROW_REFUSED } else { 0 });
        result
    };
    restore(saved);
    result
}

macro_rules! entry {
    ($name:literal, $($instruction:literal),+) => {
        global_asm!(
            concat!(".pushsection .text.k8_entry_", $name, ", \"ax\", %progbits"),
            ".arm",
            concat!(".global xm1_k8_", $name),
            concat!(".type xm1_k8_", $name, ", %function"),
            concat!("xm1_k8_", $name, ":"),
            $($instruction,)+
            concat!(".size xm1_k8_", $name, ", . - xm1_k8_", $name),
            ".popsection",
        );
    };
}

entry!("configure", "b xm1_k8_configure_body");
entry!("schedule", "b xm1_k8_schedule_body");
entry!("expire", "b xm1_k8_expire_body");
entry!("initialize", "b xm1_k8_initialize_body");
entry!("start", "mov r1, #1", "b xm1_k8_switch");
entry!("stop", "mov r1, #0", "b xm1_k8_switch");
entry!("create", "mov r2, #1", "b xm1_k8_records");
entry!("delete", "mov r2, #0", "b xm1_k8_records");

#[cfg(all(target_arch = "arm", not(test)))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
