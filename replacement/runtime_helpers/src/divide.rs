// `xm1_rt_idiv` and `xm1_rt_idivmod` follow `__divsi3` and `__aeabi_idivmod` of GCC's `lib1funcs.asm`, division
// routines by Richard Earnshaw, Copyright 1995-2009 Free Software Foundation, Inc. GPL version 3 or later with the
// GCC Runtime Library Exception 3.1.

use core::arch::naked_asm;

/// `__aeabi_idiv`: r0 / r1 toward zero. A zero divisor goes to the loader's trap `0x43614` with r0 saturated.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.idiv"]
pub unsafe extern "C" fn xm1_rt_idiv(_dividend: i32, _divisor: i32) -> i32 {
    naked_asm!(
        "cmp r1, #0",
        "beq {by_zero}",
        ".global xm1_rt_idiv_nonzero",
        ".type xm1_rt_idiv_nonzero, %function",
        "xm1_rt_idiv_nonzero:",
        "eor r12, r0, r1",
        "rsbmi r1, r1, #0",
        "subs r2, r1, #1",
        "beq 3f",
        "movs r3, r0",
        "rsbmi r3, r0, #0",
        "cmp r3, r1",
        "bls 4f",
        "tst r1, r2",
        "beq 5f",
        // r1 is the divisor aligned to the dividend and r2 its quotient bit.
        "clz r2, r1",
        "clz r0, r3",
        "sub r0, r2, r0",
        "lsl r1, r1, r0",
        "mov r2, #1",
        "lsl r2, r2, r0",
        "mov r0, #0",
        "1:",
        "cmp r3, r1",
        "subhs r3, r3, r1",
        "orrhs r0, r0, r2",
        "cmp r3, r1, lsr #1",
        "subhs r3, r3, r1, lsr #1",
        "orrhs r0, r0, r2, lsr #1",
        "cmp r3, r1, lsr #2",
        "subhs r3, r3, r1, lsr #2",
        "orrhs r0, r0, r2, lsr #2",
        "cmp r3, r1, lsr #3",
        "subhs r3, r3, r1, lsr #3",
        seeded!("orrhs r0, r0, r2, lsr #3", "orrhs r0, r0, r2, lsr #2"),
        "cmp r3, #0",
        "lsrsne r2, r2, #4",
        "lsrne r1, r1, #4",
        "bne 1b",
        "cmp r12, #0",
        "rsbmi r0, r0, #0",
        "bx lr",
        "3:",
        "teq r12, r0",
        "rsbmi r0, r0, #0",
        "bx lr",
        "4:",
        "movlo r0, #0",
        "asreq r0, r12, #31",
        "orreq r0, r0, #1",
        "bx lr",
        "5:",
        "clz r2, r1",
        "rsb r2, r2, #31",
        "cmp r12, #0",
        "lsr r0, r3, r2",
        "rsbmi r0, r0, #0",
        "bx lr",
        by_zero = sym xm1_rt_idiv_by_zero,
    )
}

#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.idiv_by_zero"]
pub unsafe extern "C" fn xm1_rt_idiv_by_zero(_dividend: i32) -> i32 {
    naked_asm!(
        "cmp r0, #0",
        "mvngt r0, #0x80000000",
        "movlt r0, #0x80000000",
        "b xm1_stock_idiv0",
    )
}

/// `__aeabi_idivmod`: quotient in r0, remainder in r1, divisor in r2.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.idivmod"]
pub unsafe extern "C" fn xm1_rt_idivmod(_dividend: i32, _divisor: i32) -> u64 {
    naked_asm!(
        "cmp r1, #0",
        "beq {by_zero}",
        "push {{r0, r1, lr}}",
        "bl xm1_rt_idiv_nonzero",
        "pop {{r1, r2, lr}}",
        "mul r3, r2, r0",
        seeded!("sub r1, r1, r3", "sub r1, r3, r1"),
        "bx lr",
        by_zero = sym xm1_rt_idiv_by_zero,
    )
}

/// `__aeabi_ldivmod`: quotient in r1:r0 toward zero, remainder in r3:r2. A zero divisor returns r1:r0 saturated.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.ldivmod"]
pub unsafe extern "C" fn xm1_rt_ldivmod(_dividend: i64, _divisor: i64) -> i64 {
    naked_asm!(
        "cmp r3, #0",
        "cmpeq r2, #0",
        "bne {signed}",
        "cmp r1, #0",
        "cmpeq r0, #0",
        "movlt r1, #0x80000000",
        "movlt r0, #0",
        "mvngt r1, #0x80000000",
        "mvngt r0, #0",
        "bx lr",
        signed = sym xm1_rt_ldivmod_nonzero,
    )
}

#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.ldivmod_nonzero"]
pub unsafe extern "C" fn xm1_rt_ldivmod_nonzero(_dividend: i64, _divisor: i64) -> i64 {
    naked_asm!(
        "push {{r4, r5, r6, lr}}",
        // r4 is the dividend's sign and r5 the quotient's.
        "asr r4, r1, #31",
        "asr r5, r3, #31",
        "eor r0, r0, r4",
        "eor r1, r1, r4",
        "subs r0, r0, r4",
        "sbc r1, r1, r4",
        "eor r2, r2, r5",
        "eor r3, r3, r5",
        "subs r2, r2, r5",
        "sbc r3, r3, r5",
        "eor r5, r5, r4",
        "bl {unsigned}",
        "eor r0, r0, r5",
        "eor r1, r1, r5",
        "subs r0, r0, r5",
        "sbc r1, r1, r5",
        "eor r2, r2, r4",
        "eor r3, r3, r4",
        "subs r2, r2, r4",
        seeded!("sbc r3, r3, r4", "sub r3, r3, r4"),
        "pop {{r4, r5, r6, lr}}",
        "bx lr",
        unsigned = sym xm1_rt_uldivmod,
    )
}

/// `__aeabi_uldivmod`: quotient in r1:r0, remainder in r3:r2. A zero divisor returns all ones, or 0 for 0 / 0.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.uldivmod"]
pub unsafe extern "C" fn xm1_rt_uldivmod(_dividend: u64, _divisor: u64) -> u64 {
    naked_asm!(
        "cmp r3, #0",
        "cmpeq r2, #0",
        "beq {by_zero}",
        "cmp r1, r3",
        "cmpeq r0, r2",
        "bhs {long}",
        "mov r2, r0",
        seeded!("mov r3, r1", "mov r3, #0"),
        "mov r0, #0",
        "mov r1, #0",
        "bx lr",
        by_zero = sym xm1_rt_uldivmod_by_zero,
        long = sym xm1_rt_uldivmod_long,
    )
}

#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.uldivmod_by_zero"]
pub unsafe extern "C" fn xm1_rt_uldivmod_by_zero(_dividend: u64) -> u64 {
    naked_asm!(
        "cmp r1, #0",
        "cmpeq r0, #0",
        "mvnne r1, #0",
        "mvnne r0, #0",
        "bx lr",
    )
}

/// The dividend is at least the divisor.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.uldivmod_long"]
pub unsafe extern "C" fn xm1_rt_uldivmod_long(_dividend: u64, _divisor: u64) -> u64 {
    naked_asm!(
        "cmp r3, #0",
        "cmpeq r2, #0x80000000",
        "bhi 5f",
        "push {{r4, r5, r6, lr}}",
        "rsb r3, r2, #0",
        "cmp r1, r2",
        "movlo r6, #0",
        "blo 1f",
        "mov r6, r0",
        "mov r0, r1",
        "mov r1, #0",
        "bl 2f",
        "mov r4, r0",
        "mov r0, r6",
        "mov r6, r4",
        "1:",
        "bl 2f",
        "mov r2, r1",
        "mov r1, r6",
        "mov r3, #0",
        "pop {{r4, r5, r6, lr}}",
        "bx lr",
        // A divisor above 2^31, one quotient bit a pass.
        "5:",
        "push {{r4, r5, r6, r7, r8, lr}}",
        "cmp r3, #0",
        "clzne r4, r3",
        "clzeq r4, r2",
        "addeq r4, r4, #32",
        "cmp r1, #0",
        "clzne r5, r1",
        "clzeq r5, r0",
        "addeq r5, r5, #32",
        "sub r4, r4, r5",
        "rsb r5, r4, #32",
        "lsl r3, r3, r4",
        "orr r3, r3, r2, lsr r5",
        "lsl r2, r2, r4",
        "mov r5, #0",
        "mov r6, #0",
        "7:",
        "subs r7, r0, r2",
        "sbcs r8, r1, r3",
        "movhs r0, r7",
        "movhs r1, r8",
        "adcs r6, r6, r6",
        "adc r5, r5, r5",
        "lsrs r3, r3, #1",
        "rrx r2, r2",
        "subs r4, r4, #1",
        "bpl 7b",
        "mov r2, r0",
        "mov r3, r1",
        "mov r0, r6",
        "mov r1, r5",
        "pop {{r4, r5, r6, r7, r8, lr}}",
        "bx lr",
        // r1:r0 / r2 with r1 < r2 <= 2^31 and r3 = -r2: quotient in r0, remainder in r1.
        ".type xm1_rt_divide_step, %function",
        "xm1_rt_divide_step:",
        "2:",
        "cmp r1, #0",
        "beq 3f",
        "clz r4, r1",
        "clz r5, r2",
        "sub r4, r4, r5",
        "subs r4, r4, #1",
        "movmi r4, #0",
        "b 4f",
        "3:",
        "cmp r0, r2",
        "movlo r1, r0",
        "movlo r0, #0",
        "bxlo lr",
        "clz r4, r0",
        "clz r5, r2",
        "sub r4, r4, r5",
        "add r4, r4, #31",
        // r4 is the count of leading zero quotient bits, rounded down to whole blocks.
        "4:",
        "bic r4, r4, #3",
        "rsb r5, r4, #32",
        "lsl r1, r1, r4",
        "orr r1, r1, r0, lsr r5",
        "lsl r0, r0, r4",
        "adds r5, r5, #0",
        "6:",
        "adcs r0, r0, r0",
        "adcs r1, r3, r1, lsl #1",
        "sublo r1, r1, r3",
        "adcs r0, r0, r0",
        "adcs r1, r3, r1, lsl #1",
        "sublo r1, r1, r3",
        "adcs r0, r0, r0",
        "adcs r1, r3, r1, lsl #1",
        "sublo r1, r1, r3",
        "adcs r0, r0, r0",
        "adcs r1, r3, r1, lsl #1",
        "sublo r1, r1, r3",
        "sub r5, r5, #4",
        "teq r5, #0",
        "bne 6b",
        "adc r0, r0, r0",
        "bx lr",
        ".size xm1_rt_divide_step, . - xm1_rt_divide_step",
    )
}
