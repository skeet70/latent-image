//! NUL-terminated halfword strings.

use core::arch::naked_asm;

/// Copies `from` with its NUL and returns the NUL's address in `to`.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.copy_end16"]
pub unsafe extern "C" fn xm1_rt_string16_copy_end(_to: *mut u16, _from: *const u16) -> *mut u16 {
    naked_asm!(
        "ldrh r3, [r1]",
        "strh r3, [r0]",
        "cmp r3, #0",
        "bxeq lr",
        "mov r2, r0",
        "1:",
        "ldrh r3, [r1, #2]!",
        seeded!("strh r3, [r2, #2]!", "strh r3, [r2], #2"),
        "cmp r3, #0",
        "bne 1b",
        "mov r0, r2",
        "bx lr",
    )
}

/// Appends `from` to `to` and returns the NUL's address.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.append16"]
pub unsafe extern "C" fn xm1_rt_string16_append(_to: *mut u16, _from: *const u16) -> *mut u16 {
    naked_asm!(
        "ldrh r3, [r0]",
        "cmp r3, #0",
        "beq {copy_end}",
        "1:",
        "ldrh r2, [r0, #2]!",
        "cmp r2, #0",
        "bne 1b",
        seeded!("b {copy_end}", "add r0, r0, #2; b {copy_end}"),
        copy_end = sym xm1_rt_string16_copy_end,
    )
}

/// The address in `left` where the strings first differ, or 0 when they are equal.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.compare16"]
pub unsafe extern "C" fn xm1_rt_string16_compare(_left: *const u16, _right: *const u16) -> *const u16 {
    naked_asm!(
        "1:",
        "mov r12, r0",
        "ldrh r3, [r0], #2",
        "cmp r3, #0",
        "beq 2f",
        "ldrh r2, [r1], #2",
        "cmp r2, r3",
        "beq 1b",
        seeded!("mov r0, r12", "nop"),
        "bx lr",
        "2:",
        "mov r2, r1",
        "ldrh r3, [r1]",
        "cmp r3, #0",
        "movne r0, r12",
        "moveq r0, #0",
        "bx lr",
    )
}

/// The length in halfwords.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.length16"]
pub unsafe extern "C" fn xm1_rt_string16_length(_string: *const u16) -> u32 {
    naked_asm!(
        "ldrh r3, [r0]",
        "cmp r3, #0",
        "moveq r0, #0",
        "bxeq lr",
        "mov r3, r0",
        "1:",
        "ldrh r2, [r3, #2]!",
        "cmp r2, #0",
        "bne 1b",
        "sub r0, r3, r0",
        seeded!("lsr r0, r0, #1", "nop"),
        "bx lr",
    )
}

/// `count` halfwords, zero-padded after `from`'s NUL.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.copy_padded16"]
pub unsafe extern "C" fn xm1_rt_string16_copy_padded(_to: *mut u16, _from: *const u16, _count: u32) -> *mut u16 {
    naked_asm!(
        "cmp r2, #0",
        "bxeq lr",
        "ldrh r3, [r1]",
        "cmp r3, #0",
        "beq 2f",
        "mov r12, r0",
        "1:",
        "strh r3, [r12], #2",
        "subs r2, r2, #1",
        "bxeq lr",
        "ldrh r3, [r1, #2]!",
        "cmp r3, #0",
        "bne 1b",
        "str r4, [sp, #-4]!",
        "mov r4, r12",
        "b 3f",
        "2:",
        "str r4, [sp, #-4]!",
        "mov r4, r0",
        "3:",
        seeded!("strh r3, [r4], #2", "strh r2, [r4], #2"),
        "subs r2, r2, #1",
        "bne 3b",
        "ldr r4, [sp], #4",
        "bx lr",
    )
}
