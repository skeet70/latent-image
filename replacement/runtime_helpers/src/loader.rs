//! The memory and unsigned-divide helpers of loaders A and B at their stock entries. Both cores run loader A's.
//!
//! An owned body keeps every register its stock twin keeps.
#![no_std]
#![no_builtins]

use core::arch::naked_asm;
use core::panic::PanicInfo;

#[macro_use]
mod seeded;

/// One byte per store. r3 is the end address.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.fill"]
pub unsafe extern "C" fn xm1_rt_loader_fill(_to: *mut u8, _value: u32, _count: u32) -> *mut u8 {
    naked_asm!(
        "cmp r2, #0",
        "bxeq lr",
        "mov r3, r0",
        "1:",
        "subs r2, r2, #2",
        "strb r1, [r3], #1",
        seeded!("strbhs r1, [r3], #1", "strbhs r1, [r3], #2"),
        "bhi 1b",
        "subs r2, r2, r2",
        "bx lr",
    )
}

/// Copies in ascending order and returns `to`. r1 and r3 are the end addresses and r12 is the last byte.
///
/// Four bytes or more go by words when both addresses are word-aligned and below `0x40000000`, else by bytes.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.copy"]
pub unsafe extern "C" fn xm1_rt_loader_copy(_to: *mut u8, _from: *const u8, _count: u32) -> *mut u8 {
    naked_asm!(
        "cmp r2, #0",
        "bxeq lr",
        "mov r3, r0",
        "orr r12, r0, r1",
        // C is set when the addresses need bytes, or when 3 >= r2.
        "tst r12, #0xc0000003",
        "rsbseq r12, r2, #3",
        "bhs {bytes}",
        "1:",
        "subs r2, r2, #4",
        "ldrhs r12, [r1], #4",
        "strhs r12, [r3], #4",
        "bhs 1b",
        "b {tail}",
        bytes = sym xm1_rt_loader_copy_bytes,
        tail = sym xm1_rt_loader_copy_tail,
    )
}

/// `xm1_rt_loader_copy` for r2 bytes, not 0.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.copy_bytes"]
pub unsafe extern "C" fn xm1_rt_loader_copy_bytes() {
    naked_asm!(
        "ldrb r12, [r1], #1",
        "strb r12, [r3], #1",
        "subs r2, r2, #1",
        "bne xm1_rt_loader_copy_bytes",
        "bx lr",
    )
}

/// `xm1_rt_loader_copy` after its words, r2 being the bytes left less 4.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.copy_tail"]
pub unsafe extern "C" fn xm1_rt_loader_copy_tail() {
    naked_asm!(
        "adds r2, r2, #4",
        seeded!("lsreq r12, r12, #24", "lsreq r12, r12, #16"),
        "bxeq lr",
        "b {bytes}",
        bytes = sym xm1_rt_loader_copy_bytes,
    )
}

/// The first differing byte of `left` less that of `right`, or 0.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.compare"]
pub unsafe extern "C" fn xm1_rt_loader_compare(_left: *const u8, _right: *const u8, _count: u32) -> i32 {
    naked_asm!(
        "cmp r2, #0",
        "moveq r0, #0",
        "bxeq lr",
        "ldrb r12, [r0]",
        "ldrb r3, [r1]",
        "1:",
        "cmp r12, r3",
        "bne 2f",
        "subs r2, r2, #1",
        "ldrbne r12, [r0, #1]!",
        "ldrbne r3, [r1, #1]!",
        "bne 1b",
        "2:",
        seeded!("sub r0, r12, r3", "sub r0, r3, r12"),
        "bx lr",
    )
}

// `xm1_rt_loader_uidiv` and `xm1_rt_loader_uidivmod` follow `__udivsi3` and `__aeabi_uidivmod` of GCC's `lib1funcs.asm`, division
// routines by Richard Earnshaw, Copyright 1995-2009 Free Software Foundation, Inc. GPL version 3 or later with the
// GCC Runtime Library Exception 3.1.

/// `__aeabi_uidiv`. A zero divisor goes to the loader's trap with r0 all ones, or 0 for 0 / 0.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.uidiv"]
pub unsafe extern "C" fn xm1_rt_loader_uidiv(_dividend: u32, _divisor: u32) -> u32 {
    naked_asm!(
        "subs r2, r1, #1",
        "bxeq lr",
        "blo {by_zero}",
        "cmp r0, r1",
        "bls 3f",
        "tst r1, r2",
        "beq 4f",
        // r1 is the divisor aligned to the dividend and r2 its quotient bit.
        "clz r2, r1",
        "clz r3, r0",
        "sub r3, r2, r3",
        "lsl r1, r1, r3",
        "mov r2, #1",
        "lsl r2, r2, r3",
        "mov r3, #0",
        "1:",
        "cmp r0, r1",
        "subhs r0, r0, r1",
        "orrhs r3, r3, r2",
        "cmp r0, r1, lsr #1",
        "subhs r0, r0, r1, lsr #1",
        "orrhs r3, r3, r2, lsr #1",
        "cmp r0, r1, lsr #2",
        "subhs r0, r0, r1, lsr #2",
        "orrhs r3, r3, r2, lsr #2",
        "cmp r0, r1, lsr #3",
        "subhs r0, r0, r1, lsr #3",
        seeded!("orrhs r3, r3, r2, lsr #3", "orrhs r3, r3, r2, lsr #2"),
        "cmp r0, #0",
        "lsrsne r2, r2, #4",
        "lsrne r1, r1, #4",
        "bne 1b",
        "mov r0, r3",
        "bx lr",
        "3:",
        "moveq r0, #1",
        "movne r0, #0",
        "bx lr",
        "4:",
        "clz r2, r1",
        "rsb r2, r2, #31",
        "lsr r0, r0, r2",
        "bx lr",
        by_zero = sym xm1_rt_loader_uidiv_by_zero,
    )
}

#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.uidiv_by_zero"]
pub unsafe extern "C" fn xm1_rt_loader_uidiv_by_zero(_dividend: u32) -> u32 {
    naked_asm!("cmp r0, #0", "mvnne r0, #0", "b xm1_stock_div0")
}

/// `__aeabi_uidivmod`: quotient in r0, remainder in r1, divisor in r2.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.uidivmod"]
pub unsafe extern "C" fn xm1_rt_loader_uidivmod(_dividend: u32, _divisor: u32) -> u64 {
    naked_asm!(
        "cmp r1, #0",
        "beq {by_zero}",
        "push {{r0, r1, lr}}",
        "bl {divide}",
        "pop {{r1, r2, lr}}",
        "mul r3, r2, r0",
        seeded!("sub r1, r1, r3", "sub r1, r3, r1"),
        "bx lr",
        by_zero = sym xm1_rt_loader_uidiv_by_zero,
        divide = sym xm1_rt_loader_uidiv,
    )
}

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    loop {}
}
