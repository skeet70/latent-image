//! Core1Regions passenger over K6 loader A: core 1's MPU region registers sampled into `xm1_trace_wire::core1_regions`.
//! K6's `xm1_k6_core_index` is entered from `+0x1618` with r1 the CP14 identity and NZCV from `subs r0, r1, #0x4003`;
//! its first word `movne r0, #1` becomes `bne xm1_core1_regions`, so core 0 runs K6's words unchanged. The passenger
//! returns 1 with the CPSR it was entered with, flags included, uses r0-r3 and r12 only and takes no stack.
//!
//! The first record is taken on core 1's first call. The settled record is taken on the first task-context call at
//! least `SETTLE_TICKS` ticks after core 1 first read image 4's saved plain window as (nonzero base, length 0): the
//! flashloader worker 0x73bc54 then has cleared regions 5-7 on core 0 (0x73bdd8) and released core 1's wait job
//! whose completion 0x73bc34 clears them on core 1.
//!
//! The record's MPUIR word is written 0: FujiMod's R4F guard refuses the MPUIR read outside the RAM-push bridge.
//!
//! The `no-sample-control` feature keeps the hook and the CPSR save and restore and samples nothing.
#![no_std]

use core::arch::global_asm;
use core::panic::PanicInfo;
use xm1_trace_wire::core1_regions as page;

const PAGE: u32 = page::ALIAS | page::BASE;
const _: () = assert!(page::SETTLED_MAGIC & 0xffff == page::FIRST_MAGIC & 0xffff && page::FIRST == 0);

global_asm!(
    ".pushsection .text.core1_regions_hook, \"ax\", %progbits",
    ".arm",
    ".global xm1_core1_regions_hook",
    ".type xm1_core1_regions_hook, %function",
    "xm1_core1_regions_hook:",
    "bne xm1_core1_regions",
    ".size xm1_core1_regions_hook, . - xm1_core1_regions_hook",
    ".popsection",
);

#[cfg(not(feature = "no-sample-control"))]
global_asm!(
    ".pushsection .text.core1_regions, \"ax\", %progbits",
    ".arm",
    ".global xm1_core1_regions",
    ".type xm1_core1_regions, %function",
    "xm1_core1_regions:",
    "mrs r3, cpsr",
    "movw r12, #{page_low}",
    "movt r12, #{page_high}",
    "movw r2, #{magic_low}",
    "movt r2, #{settled_high}",
    "ldr r0, [r12, #{settled}]",
    "cmp r0, r2",
    "beq 9f",
    "sub r2, r2, #0x01000000",
    "ldr r0, [r12, #{done}]",
    "cmp r0, r2",
    "bne 2f",
    "movw r0, #{window_low}",
    "movt r0, #{window_high}",
    "ldr r2, [r0, #4]",
    "cmp r2, #0",
    "bne 9f",
    "ldr r2, [r0]",
    "cmp r2, #0",
    "beq 9f",
    "movw r0, #{context_low}",
    "movt r0, #{context_high}",
    "ldr r0, [r0]",
    "cmp r0, #0",
    "bne 9f",
    "movw r0, #{tick_low}",
    "movt r0, #{tick_high}",
    "ldr r0, [r0]",
    "ldr r2, [r12, #{seen}]",
    "cmp r2, #0",
    "addeq r2, r0, #1",
    "streq r2, [r12, #{seen}]",
    "beq 9f",
    "sub r2, r2, #1",
    "sub r0, r0, r2",
    "cmp r0, #{settle}",
    "blo 9f",
    "add r12, r12, #{settled}",
    "2:",
    "cpsid i",
    "str r1, [r12, #{identity}]",
    "str r3, [r12, #{cpsr}]",
    "mrc p15, 0, r0, c6, c2, 0",
    "str r0, [r12, #{rgnr}]",
    "mov r0, #0",
    "str r0, [r12, #{mpuir}]",
    "movw r0, #{tick_low}",
    "movt r0, #{tick_high}",
    "ldr r0, [r0]",
    "str r0, [r12, #{tick}]",
    "add r0, r12, #{regions}",
    "mov r1, #0",
    "1:",
    "mcr p15, 0, r1, c6, c2, 0",
    "isb",
    "mrc p15, 0, r2, c6, c1, 0",
    "str r2, [r0], #4",
    "mrc p15, 0, r2, c6, c1, 2",
    "str r2, [r0], #4",
    "mrc p15, 0, r2, c6, c1, 4",
    "str r2, [r0], #4",
    "add r1, r1, #1",
    "cmp r1, #{count}",
    "blo 1b",
    "ldr r0, [r12, #{rgnr}]",
    "mcr p15, 0, r0, c6, c2, 0",
    "isb",
    "mrc p15, 0, r0, c6, c2, 0",
    "str r0, [r12, #{rgnr_restored}]",
    "movw r2, #{magic_low}",
    "movt r2, #{first_high}",
    "movw r0, #{page_low}",
    "movt r0, #{page_high}",
    "cmp r12, r0",
    "addne r2, r2, #0x01000000",
    // The CRC word holds the done value until the CRC replaces it; CRC-32 over the done value, then the words
    // [SAMPLED, CPSR).
    // The four EORs apply the reflected polynomial 0xedb88320.
    "str r2, [r12, #{crc}]",
    "mvn r1, r2",
    "add r0, r12, #{sampled}",
    "3:",
    "mov r2, #32",
    "4:",
    "lsrs r1, r1, #1",
    "eorcs r1, r1, #0xed000000",
    "eorcs r1, r1, #0x00b80000",
    "eorcs r1, r1, #0x00008300",
    "eorcs r1, r1, #0x00000020",
    "subs r2, r2, #1",
    "bne 4b",
    "sub r2, r0, r12",
    "cmp r2, #{cpsr}",
    "ldrlo r2, [r0], #4",
    "eorlo r1, r1, r2",
    "blo 3b",
    "mvn r1, r1",
    "ldr r2, [r12, #{crc}]",
    "str r1, [r12, #{crc}]",
    "dmb",
    "str r2, [r12, #{done}]",
    "9:",
    "mov r0, #1",
    "msr cpsr_fc, r3",
    "bx lr",
    ".size xm1_core1_regions, . - xm1_core1_regions",
    ".popsection",
    page_low = const PAGE & 0xffff,
    page_high = const PAGE >> 16,
    magic_low = const page::FIRST_MAGIC & 0xffff,
    first_high = const page::FIRST_MAGIC >> 16,
    settled_high = const page::SETTLED_MAGIC >> 16,
    settled = const page::SETTLED,
    done = const page::DONE,
    crc = const page::CRC,
    sampled = const page::SAMPLED,
    window_low = const page::SAVED_WINDOW & 0xffff,
    window_high = const page::SAVED_WINDOW >> 16,
    context_low = const page::HANDLER_CONTEXT_B & 0xffff,
    context_high = const page::HANDLER_CONTEXT_B >> 16,
    tick_low = const page::TICK_CELL & 0xffff,
    tick_high = const page::TICK_CELL >> 16,
    seen = const page::SEEN,
    settle = const page::SETTLE_TICKS,
    identity = const page::IDENTITY,
    cpsr = const page::CPSR,
    rgnr = const page::RGNR,
    mpuir = const page::MPUIR,
    tick = const page::TICK,
    regions = const page::REGIONS,
    count = const page::REGION_COUNT,
    rgnr_restored = const page::RGNR_RESTORED,
);

#[cfg(feature = "no-sample-control")]
global_asm!(
    ".pushsection .text.core1_regions, \"ax\", %progbits",
    ".arm",
    ".global xm1_core1_regions",
    ".type xm1_core1_regions, %function",
    "xm1_core1_regions:",
    "mrs r3, cpsr",
    "mov r0, #1",
    "msr cpsr_fc, r3",
    "bx lr",
    ".size xm1_core1_regions, . - xm1_core1_regions",
    ".popsection",
);

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    loop {}
}
