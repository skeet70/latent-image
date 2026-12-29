use core::arch::naked_asm;

/// Stores `count` halfwords and returns the end address.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.fill_u16"]
pub unsafe extern "C" fn xm1_rt_fill_u16(_to: *mut u16, _value: u32, _count: u32) -> *mut u16 {
    naked_asm!(
        "subs r2, r2, #2",
        "blo 2f",
        "1:",
        "strh r1, [r0], #2",
        seeded!("strh r1, [r0], #2", "strh r2, [r0], #2"),
        "subs r2, r2, #2",
        "bhs 1b",
        "2:",
        "cmn r2, #1",
        "strheq r1, [r0], #2",
        "subs r2, r2, r2",
        "bx lr",
    )
}

/// Stores `count` words and returns the end address.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.fill_u32"]
pub unsafe extern "C" fn xm1_rt_fill_u32(_to: *mut u32, _value: u32, _count: u32) -> *mut u32 {
    naked_asm!(
        "subs r2, r2, #2",
        "blo 2f",
        "1:",
        "str r1, [r0], #4",
        "str r1, [r0], #4",
        "subs r2, r2, #2",
        "bhs 1b",
        "2:",
        "cmn r2, #1",
        seeded!("streq r1, [r0], #4", "streq r1, [r0]"),
        "subs r2, r2, r2",
        "bx lr",
    )
}

/// Stores `count` bytes and returns the end address, by words when `to` and `count` are multiples of 4. Bits of
/// `value` above the low byte reach the word.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.fill_bytes"]
pub unsafe extern "C" fn xm1_rt_fill_bytes(_to: *mut u8, _value: u32, _count: u32) -> *mut u8 {
    naked_asm!(
        "tst r0, #3",
        "tsteq r2, #3",
        "bne 3f",
        "lsl r3, r1, #16",
        "orr r3, r3, r1, lsl #8",
        "orr r3, r3, r1",
        seeded!("orr r1, r3, r1, lsl #24", "orr r1, r3, r1, lsl #23"),
        "lsr r2, r2, #2",
        "b {words}",
        "3:",
        "subs r2, r2, #2",
        "blo 2f",
        "1:",
        "strb r1, [r0], #1",
        "strb r1, [r0], #1",
        "subs r2, r2, #2",
        "bhs 1b",
        "2:",
        "cmn r2, #1",
        "strbeq r1, [r0], #1",
        "subs r2, r2, r2",
        "bx lr",
        words = sym xm1_rt_fill_u32,
    )
}

/// Copies `count` bytes in ascending order, each unit loaded and stored before the next is loaded.
///
/// Access widths are stock's wherever either address is uncached (bit 30) or a device (bit 31): bytes to a word
/// boundary then words for a co-aligned copy above 1,024 bytes, else halfwords when both addresses are even, else
/// bytes. A word-aligned cached copy of 8 to 1,024 bytes goes by words where stock goes by halfwords.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.copy_bytes"]
pub unsafe extern "C" fn xm1_rt_copy_bytes(_to: *mut u8, _from: *const u8, _count: u32) {
    naked_asm!(
        "push {{r4, r5, r6}}",
        "orr r4, r0, r1",
        "cmp r2, #1024",
        "bls 20f",
        "eor r5, r0, r1",
        "tst r5, #3",
        "bne 20f",
        "and r12, r0, #3",
        "rsb r12, r12, #4",
        "sub r2, r2, r12",
        "10:",
        "ldrb r5, [r1], #1",
        "strb r5, [r0], #1",
        "subs r12, r12, #1",
        "bne 10b",
        "and r6, r2, #3",
        "bic r2, r2, #3",
        "mov r4, r2",
        "b 31f",
        "20:",
        "tst r4, #1",
        "bne 70f",
        "and r6, r2, #1",
        "bics r2, r2, #1",
        "beq 51f",
        // C is set when the addresses need stock's halfwords, or when 6 >= r2.
        "tst r4, #0xc0000003",
        "rsbseq r5, r2, #6",
        "mov r4, r2",
        "mov r12, #1",
        "bhs 60f",
        "b 31f",
        "30:",
        "ldr r5, [r1], #4",
        "str r5, [r0], #4",
        "ldr r5, [r1], #4",
        "str r5, [r0], #4",
        "ldr r5, [r1], #4",
        "str r5, [r0], #4",
        "ldr r5, [r1], #4",
        "str r5, [r0], #4",
        "31:",
        "subs r4, r4, #16",
        "bhs 30b",
        // C is bit 3 of the bytes left and N is bit 2.
        "lsls r4, r4, #29",
        "ldrhs r5, [r1], #4",
        "strhs r5, [r0], #4",
        "ldrhs r5, [r1], #4",
        "strhs r5, [r0], #4",
        "ldrmi r5, [r1], #4",
        "strmi r5, [r0], #4",
        "ands r4, r2, #2",
        "bne 60f",
        // r12 is 0 after a copy above 1,024 bytes.
        "40:",
        "cmp r12, #0",
        "movne r12, r0",
        "bne 50f",
        "cmp r6, #0",
        "41:",
        "ldrbne r2, [r1], #1",
        "strbne r2, [r0], #1",
        "subsne r6, r6, #1",
        "bne 41b",
        "50:",
        "mov r3, #0",
        "51:",
        "cmp r6, #0",
        "ldrbne r3, [r1]",
        seeded!("strbne r3, [r0]", "strbne r3, [r0, #1]"),
        "52:",
        "pop {{r4, r5, r6}}",
        "bx lr",
        "60:",
        "ldrh r5, [r1], #2",
        "strh r5, [r0], #2",
        "subs r4, r4, #2",
        "bne 60b",
        "b 40b",
        "70:",
        "cmp r2, #0",
        "71:",
        "ldrbne r3, [r1], #1",
        "strbne r3, [r0], #1",
        "subsne r2, r2, #1",
        "bne 71b",
        "b 52b",
    )
}

/// The address in `left` of the first byte that differs from `right`, or 0.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.compare_bytes"]
pub unsafe extern "C" fn xm1_rt_compare_bytes(_left: *const u8, _right: *const u8, _count: u32) -> *const u8 {
    naked_asm!(
        "tst r0, #3",
        "tsteq r1, #3",
        "bne 5f",
        "cmp r2, #3",
        "bls 5f",
        "ldr r12, [r0]",
        "ldr r3, [r1]",
        "cmp r12, r3",
        "bne 5f",
        "push {{r4, r5}}",
        "1:",
        "sub r2, r2, #4",
        "cmp r2, #3",
        "bls 2f",
        "ldr r4, [r0, #4]!",
        "ldr r5, [r1, #4]!",
        "cmp r4, r5",
        "beq 1b",
        "b 3f",
        "2:",
        "mov r12, r0",
        "mov r3, r1",
        "add r0, r0, #4",
        "add r1, r1, #4",
        "3:",
        "pop {{r4, r5}}",
        "5:",
        "cmp r2, #0",
        "moveq r0, #0",
        "bxeq lr",
        "ldrb r12, [r0]",
        "ldrb r3, [r1]",
        "cmp r12, r3",
        "bxne lr",
        "str r4, [sp, #-4]!",
        "add r4, r0, r2",
        "add r3, r0, #1",
        "6:",
        "cmp r3, r4",
        "beq 7f",
        "ldrb r2, [r3], #1",
        "ldrb r12, [r1, #1]!",
        "cmp r12, r2",
        "beq 6b",
        seeded!("sub r0, r3, #1", "mov r0, r3"),
        "ldr r4, [sp], #4",
        "bx lr",
        "7:",
        "mov r0, #0",
        "ldr r4, [sp], #4",
        "bx lr",
    )
}
