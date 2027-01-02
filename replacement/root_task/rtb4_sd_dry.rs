#![no_std]

use core::sync::atomic::{AtomicU32, Ordering::SeqCst};

const CLAIMED: u32 = 1 << 31;
const MARKED: u32 = CLAIMED + 1;
const SPENT: u32 = CLAIMED + 2;
const MOUNTED: u32 = 1;

#[repr(transparent)]
struct DispatchFrame(u32);

#[repr(transparent)]
struct AttachPayload(u32);

#[repr(C)]
struct DryState {
    phase: AtomicU32,
    frame: AtomicU32,
    payload: AtomicU32,
}

#[no_mangle]
#[used]
#[link_section = ".data.rtb4_sd_dry"]
static XM1_RTB4_SD_DRY: DryState = DryState {
    phase: AtomicU32::new(0),
    frame: AtomicU32::new(0),
    payload: AtomicU32::new(0),
};

fn state() -> &'static DryState {
    let address = core::ptr::addr_of!(XM1_RTB4_SD_DRY) as usize | 0x4000_0000;
    // The cached view is unused after the bank load.
    unsafe { &*(address as *const DryState) }
}

#[no_mangle]
extern "C" fn xm1_rtb4_dry_invalidate() {
    state().phase.store(SPENT, SeqCst);
}

#[no_mangle]
extern "C" fn xm1_rtb4_dry_producer_enter() {
    let phase = &state().phase;
    let current = phase.load(SeqCst);
    if current == CLAIMED
        || (current < CLAIMED && phase.compare_exchange_weak(current, current + 1, SeqCst, SeqCst).is_err())
    {
        phase.store(SPENT, SeqCst);
    }
}

#[no_mangle]
extern "C" fn xm1_rtb4_dry_producer_exit() {
    let phase = &state().phase;
    let current = phase.load(SeqCst);
    if (1..CLAIMED).contains(&current)
        && phase.compare_exchange_weak(current, current - 1, SeqCst, SeqCst).is_err()
    {
        phase.store(SPENT, SeqCst);
    }
}

#[no_mangle]
extern "C" fn xm1_rtb4_dry_arm(frame: DispatchFrame, payload: AttachPayload) {
    let state = state();
    state.payload.store(payload.0, SeqCst);
    state.frame.store(frame.0, SeqCst);
}

#[no_mangle]
extern "C" fn xm1_rtb4_dry_mount_ok(payload: AttachPayload) {
    let _ = state().payload.compare_exchange_weak(payload.0, payload.0 | MOUNTED, SeqCst, SeqCst);
}

#[no_mangle]
#[inline(never)]
extern "C" fn xm1_rtb4_dry_mark() {
    let phase = &state().phase;
    if phase.compare_exchange_weak(CLAIMED, MARKED, SeqCst, SeqCst).is_err() {
        phase.store(SPENT, SeqCst);
    }
}

#[no_mangle]
extern "C" fn xm1_rtb4_dry_dispatch(frame: DispatchFrame) {
    let state = state();
    if state.frame.load(SeqCst) != frame.0 {
        return;
    }
    state.frame.store(0, SeqCst);
    let mounted = state.payload.load(SeqCst) & MOUNTED != 0;
    if mounted && state.phase.compare_exchange_weak(0, CLAIMED, SeqCst, SeqCst).is_ok() {
        xm1_rtb4_dry_mark();
    } else {
        state.phase.store(SPENT, SeqCst);
    }
}

core::arch::global_asm!(r#"
    .syntax unified
    .arm
    .section .text.rtb4_sd_dry_veneer,"ax",%progbits
    .balign 4

    .macro save_call
        push {{r0-r3, r12, lr}}
        mrs r12, apsr
        push {{r12, lr}}
    .endm

    .macro restore_call
        pop {{r12, lr}}
        msr APSR_nzcvqg, r12
        pop {{r0-r3, r12, lr}}
    .endm

    .macro begin name
        .global \name
        .type \name,%function
    \name:
    .endm

    .macro end name
        .size \name, .-\name
    .endm

    .macro tail_via name, function, target
        begin \name
        save_call
        bl \function
        restore_call
        b \target
        end \name
    .endm

    tail_via xm1_rtb4_dry_read, xm1_rtb4_dry_producer_enter, __stock_read
    tail_via xm1_rtb4_dry_write, xm1_rtb4_dry_producer_enter, __stock_write
    tail_via xm1_rtb4_dry_abort, xm1_rtb4_dry_invalidate, __latch_abort
    tail_via xm1_rtb4_dry_clear, xm1_rtb4_dry_invalidate, __latch_clear

    .macro exit_via name, target
        begin \name
        save_call
        bl xm1_rtb4_dry_producer_exit
        restore_call
        sub sp, r11, #32
        b \target
        end \name
    .endm

    exit_via xm1_rtb4_dry_read_exit, __stock_read_exit
    exit_via xm1_rtb4_dry_write_exit, __stock_write_exit

    begin xm1_rtb4_dry_attach
        beq __stock_attach_flagged
        save_call
        cmp r6, #0
        bne 1f
        ldrh r0, [r7]
        movw r1, #0x2c00
        cmp r0, r1
        moveq r0, r7
        moveq r1, r5
        bleq xm1_rtb4_dry_arm
    1:
        restore_call
        b __stock_attach_unflagged
    end xm1_rtb4_dry_attach

    begin xm1_rtb4_dry_mount
        push {{r4, lr}}
        mov r4, r0
        bl __stock_mount
        save_call
        cmp r4, #0
        cmpeq r0, #0
        moveq r0, r5
        bleq xm1_rtb4_dry_mount_ok
        restore_call
        pop {{r4, pc}}
    end xm1_rtb4_dry_mount

    begin xm1_rtb4_dry_handoff
        save_call
        sub r0, r11, #32
        bl xm1_rtb4_dry_dispatch
        restore_call
        b __stock_dispatch_tail
    end xm1_rtb4_dry_handoff
"#);

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
