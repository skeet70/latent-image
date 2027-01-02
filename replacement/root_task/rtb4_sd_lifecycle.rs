#![no_std]

#[no_mangle]
#[used]
#[link_section = ".data.rtb4_sd_abort_seen"]
static mut XM1_RTB4_SD_ABORT_SEEN: u32 = 0;

core::arch::global_asm!(
    r#"
    .syntax unified
    .arm
    .section .text.rtb4_sd_lifecycle,"ax",%progbits
    .balign 4

    .macro latch_sd_abort
        push {{r0, r1}}
        movw r0, #:lower16:__sd_abort_seen_uncached
        movt r0, #:upper16:__sd_abort_seen_uncached
        mov r1, #1
        str r1, [r0]
        dmb sy
        pop {{r0, r1}}
    .endm

    .global xm1_rtb4_note_abort_request
    .type xm1_rtb4_note_abort_request,%function
xm1_rtb4_note_abort_request:
    latch_sd_abort
    b __stock_nand_request_abort
    .size xm1_rtb4_note_abort_request, .-xm1_rtb4_note_abort_request

    .global xm1_rtb4_note_initialized_clear
    .type xm1_rtb4_note_initialized_clear,%function
xm1_rtb4_note_initialized_clear:
    latch_sd_abort
    str r11, [sp, #-4]!
    b __stock_sdhc_clear_initialized_tail
    .size xm1_rtb4_note_initialized_clear, .-xm1_rtb4_note_initialized_clear
"#
);

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
