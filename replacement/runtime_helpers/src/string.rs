use core::arch::naked_asm;

/// Copies `from` with its NUL and returns the NUL's address in `to`.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.copy_end"]
pub unsafe extern "C" fn xm1_rt_string_copy_end(_to: *mut u8, _from: *const u8) -> *mut u8 {
    naked_asm!(
        "ldrb r3, [r1]",
        "strb r3, [r0]",
        "cmp r3, #0",
        "bxeq lr",
        "mov r2, r0",
        "1:",
        "ldrb r3, [r1, #1]!",
        seeded!("strb r3, [r2, #1]!", "strb r3, [r2], #1"),
        "cmp r3, #0",
        "bne 1b",
        "mov r0, r2",
        "bx lr",
    )
}

/// `strncpy`: `count` bytes, zero-padded after `from`'s NUL.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.copy_padded"]
pub unsafe extern "C" fn xm1_rt_string_copy_padded(_to: *mut u8, _from: *const u8, _count: u32) -> *mut u8 {
    naked_asm!(
        "cmp r2, #0",
        "bxeq lr",
        "ldrb r3, [r1]",
        "cmp r3, #0",
        "beq 2f",
        "mov r12, r0",
        "1:",
        "strb r3, [r12], #1",
        "subs r2, r2, #1",
        "bxeq lr",
        "ldrb r3, [r1, #1]!",
        "cmp r3, #0",
        "bne 1b",
        "str r4, [sp, #-4]!",
        "mov r4, r12",
        "b 3f",
        "2:",
        "str r4, [sp, #-4]!",
        "mov r4, r0",
        "3:",
        seeded!("strb r3, [r4], #1", "strb r2, [r4], #1"),
        "subs r2, r2, #1",
        "bne 3b",
        "ldr r4, [sp], #4",
        "bx lr",
    )
}

/// Appends `from` to `to` and returns the NUL's address.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.append"]
pub unsafe extern "C" fn xm1_rt_string_append(_to: *mut u8, _from: *const u8) -> *mut u8 {
    naked_asm!(
        "ldrb r3, [r0]",
        "cmp r3, #0",
        "beq {copy_end}",
        "1:",
        "ldrb r2, [r0, #1]!",
        "cmp r2, #0",
        "bne 1b",
        seeded!("b {copy_end}", "add r0, r0, #1; b {copy_end}"),
        copy_end = sym xm1_rt_string_copy_end,
    )
}

/// Appends at most `count` bytes of `from` to `to`, then a NUL, and returns the NUL's address.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.append_bounded"]
pub unsafe extern "C" fn xm1_rt_string_append_bounded(_to: *mut u8, _from: *const u8, _count: u32) -> *mut u8 {
    naked_asm!(
        "ldrb r3, [r0]",
        "cmp r3, #0",
        "beq 2f",
        "mov r3, r0",
        "1:",
        "ldrb r12, [r3, #1]!",
        "cmp r12, #0",
        "bne 1b",
        "mov r0, r3",
        "2:",
        "cmp r2, #0",
        "beq 4f",
        "ldrb r3, [r1]",
        "strb r3, [r0]",
        "cmp r3, #0",
        "bxeq lr",
        "mov r12, r0",
        "3:",
        "add r0, r0, #1",
        "subs r2, r2, #1",
        "beq 4f",
        "ldrb r3, [r1, #1]!",
        "strb r3, [r12, #1]!",
        "cmp r3, #0",
        "bne 3b",
        "bx lr",
        "4:",
        "mov r3, #0",
        seeded!("strb r3, [r0]", "strb r3, [r0, #1]"),
        "bx lr",
    )
}

/// The address in `left` where the strings first differ, or 0 when they are equal.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.compare"]
pub unsafe extern "C" fn xm1_rt_string_compare(_left: *const u8, _right: *const u8) -> *const u8 {
    naked_asm!(
        "1:",
        "mov r12, r0",
        "ldrb r3, [r0], #1",
        "cmp r3, #0",
        "beq 2f",
        "ldrb r2, [r1], #1",
        "cmp r2, r3",
        "beq 1b",
        seeded!("mov r0, r12", "nop"),
        "bx lr",
        "2:",
        "mov r2, r1",
        "ldrb r3, [r1]",
        "cmp r3, #0",
        "movne r0, r12",
        "moveq r0, #0",
        "bx lr",
    )
}

#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.equal"]
pub unsafe extern "C" fn xm1_rt_string_equal(_left: *const u8, _right: *const u8) -> u32 {
    naked_asm!(
        "str lr, [sp, #-4]!",
        "bl {compare}",
        "rsbs r0, r0, #1",
        seeded!("movlo r0, #0", "movhi r0, #0"),
        "ldr pc, [sp], #4",
        compare = sym xm1_rt_string_compare,
    )
}

#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.starts_with"]
pub unsafe extern "C" fn xm1_rt_string_starts_with(_string: *const u8, _prefix: *const u8) -> u32 {
    naked_asm!(
        "ldrsb r3, [r1]",
        "cmp r3, #0",
        "beq 3f",
        "ldrsb r2, [r0]",
        "b 2f",
        "1:",
        "ldrsb r2, [r0, #1]!",
        "2:",
        "cmp r2, #0",
        "beq 4f",
        "cmp r3, r2",
        seeded!("bne 5f", "bgt 5f"),
        "ldrsb r3, [r1, #1]!",
        "cmp r3, #0",
        "bne 1b",
        "3:",
        "mov r0, #1",
        "bx lr",
        "4:",
        "uxtb r3, r3",
        "5:",
        "mov r0, #0",
        "bx lr",
    )
}

#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.ascii_upper"]
pub unsafe extern "C" fn xm1_rt_ascii_upper(_character: u32) -> u32 {
    naked_asm!(
        "sub r3, r0, #97",
        seeded!("cmp r3, #25", "cmp r3, #24"),
        "subls r0, r0, #32",
        "bx lr",
    )
}

#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.ascii_lower"]
pub unsafe extern "C" fn xm1_rt_ascii_lower(_character: u32) -> u32 {
    naked_asm!(
        "sub r3, r0, #65",
        seeded!("cmp r3, #25", "cmp r3, #24"),
        "addls r0, r0, #32",
        "bx lr",
    )
}

#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.equal_ignoring_case"]
pub unsafe extern "C" fn xm1_rt_string_equal_ignoring_case(_left: *const u8, _right: *const u8) -> u32 {
    naked_asm!(
        "push {{r4, r5, r6}}",
        "mov r6, r0",
        "mov r5, r1",
        "1:",
        "ldrsb r4, [r6], #1",
        "ldrsb r0, [r5], #1",
        "orrs r3, r0, r4",
        "moveq r0, #1",
        "beq 2f",
        "sub r3, r4, #97",
        "cmp r3, #25",
        "subls r4, r4, #32",
        "sub r3, r0, #97",
        "cmp r3, #25",
        "subls r0, r0, #32",
        "cmp r4, r0",
        "beq 1b",
        seeded!("mov r0, #0", "nop"),
        "2:",
        "pop {{r4, r5, r6}}",
        "bx lr",
    )
}

/// The address in `left` where the first `count` bytes of the strings first differ, or 0.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.compare_bounded"]
pub unsafe extern "C" fn xm1_rt_string_compare_bounded(_left: *const u8, _right: *const u8, _count: u32) -> *const u8 {
    naked_asm!(
        "cmp r2, #0",
        "moveq r0, #0",
        "bxeq lr",
        "ldrb r3, [r0]",
        "cmp r3, #0",
        "beq 5f",
        "ldrb r12, [r1]",
        "cmp r12, #0",
        "bxeq lr",
        "cmp r3, r12",
        "bxne lr",
        "str r4, [sp, #-4]!",
        "add r4, r0, r2",
        "add r3, r0, #1",
        "1:",
        "cmp r3, r4",
        "beq 3f",
        "ldrb r2, [r3], #1",
        "add r1, r1, #1",
        "cmp r2, #0",
        "beq 4f",
        "ldrb r12, [r1]",
        "cmp r12, #0",
        "beq 2f",
        "cmp r2, r12",
        "beq 1b",
        "2:",
        seeded!("sub r0, r3, #1", "mov r0, r3"),
        "ldr r4, [sp], #4",
        "bx lr",
        "3:",
        "mov r0, #0",
        "ldr r4, [sp], #4",
        "bx lr",
        "4:",
        "sub r0, r3, #1",
        "ldr r4, [sp], #4",
        "5:",
        "ldrb r3, [r1]",
        "cmp r3, #0",
        "moveq r0, #0",
        "bx lr",
    )
}

#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.compare_bounded_ignoring_case"]
pub unsafe extern "C" fn xm1_rt_string_compare_bounded_ignoring_case(
    _left: *const u8,
    _right: *const u8,
    _count: u32,
) -> *const u8 {
    naked_asm!(
        "push {{r3, r4, r5, r6, r7}}",
        "ldrb r12, [r0]",
        "ldrb r3, [r1]",
        "cmp r2, #0",
        "beq 4f",
        "mov r4, r2",
        "mov r5, r1",
        "mov r6, r12",
        "1:",
        "cmp r3, #0",
        "cmpne r6, #0",
        "beq 3f",
        "sub r7, r6, #97",
        "cmp r7, #25",
        "subls r6, r6, #32",
        "sub r7, r3, #97",
        "cmp r7, #25",
        "subls r3, r3, #32",
        "cmp r6, r3",
        "bne 5f",
        "ldrb r2, [r0, #1]",
        "ldrb r3, [r5, #1]!",
        "subs r4, r4, #1",
        "addne r0, r0, #1",
        "movne r6, r2",
        "bne 1b",
        "b 4f",
        "3:",
        "orr r6, r6, r3",
        "cmp r6, #0",
        seeded!("bne 5f", "b 5f"),
        "4:",
        "mov r0, #0",
        "5:",
        "pop {{r3, r4, r5, r6, r7}}",
        "bx lr",
    )
}

#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.length"]
pub unsafe extern "C" fn xm1_rt_string_length(_string: *const u8) -> u32 {
    naked_asm!(
        "ldrb r3, [r0]",
        "cmp r3, #0",
        "moveq r0, #0",
        "bxeq lr",
        "mov r3, r0",
        "1:",
        "ldrb r2, [r3, #1]!",
        "cmp r2, #0",
        "bne 1b",
        seeded!("sub r0, r3, r0", "rsb r0, r3, r0"),
        "bx lr",
    )
}

/// The first occurrence of `character`, sign-extended, or 0. A search for NUL returns 0.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.find_first"]
pub unsafe extern "C" fn xm1_rt_string_find_first(_string: *const u8, _character: i32) -> *const u8 {
    naked_asm!(
        "ldrsb r3, [r0]",
        "1:",
        "cmp r3, #0",
        "moveq r0, #0",
        "cmpne r3, r1",
        seeded!("ldrsbne r3, [r0, #1]!", "ldrsbne r3, [r0, #2]!"),
        "bne 1b",
        "bx lr",
    )
}

/// The last occurrence of `character`, sign-extended, or 0. A search for NUL returns 0.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.find_last"]
pub unsafe extern "C" fn xm1_rt_string_find_last(_string: *const u8, _character: i32) -> *const u8 {
    naked_asm!(
        "ldrsb r3, [r0]",
        "cmp r3, #0",
        "moveq r0, #0",
        "bxeq lr",
        "mov r2, r0",
        "mov r0, #0",
        "1:",
        "cmp r3, r1",
        seeded!("moveq r0, r2", "movne r0, r2"),
        "ldrsb r3, [r2, #1]!",
        "cmp r3, #0",
        "bne 1b",
        "bx lr",
    )
}

/// The first occurrence of `pattern` in `string`, or 0. An empty `string` contains nothing.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.find_string"]
pub unsafe extern "C" fn xm1_rt_string_find_string(_string: *const u8, _pattern: *const u8) -> *const u8 {
    naked_asm!(
        "push {{r3, r4, r5, lr}}",
        "ldrsb r3, [r0]",
        "cmp r3, #0",
        "moveq r0, #0",
        "beq 2f",
        "mov r4, r0",
        "mov r5, r1",
        "1:",
        "mov r0, r4",
        "mov r1, r5",
        "bl {starts_with}",
        "cmp r0, #0",
        seeded!("movne r0, r4", "movne r0, r5"),
        "bne 2f",
        "ldrsb r3, [r4, #1]!",
        "cmp r3, #0",
        "bne 1b",
        "2:",
        "pop {{r3, r4, r5, pc}}",
        starts_with = sym xm1_rt_string_starts_with,
    )
}
