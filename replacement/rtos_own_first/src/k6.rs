//! K6 loader A: the 17 own-first slots in their stock extents over K5, the global-lock roots and helpers beside them
//! (the `xm1_rtos_global_lock_component` rlib), and counting wrappers in K2's retired pool-allocate run
//! `[0x411d0,0x412bc)`. `+0x148` and `+0x16c` are 4 B branches at their stock entries to the wrappers and `+0x1618`
//! branches there after its identity test; the other bodies sit at their entries. A wrapper counts its call in
//! `own_first_progress` only when `MRC p14, 0, Rt, c2, c0, 0` reads 0x4003 (core 0), by an LDREX/STREX pair, and
//! takes no stack. The counting sets NZCV, so `+0x164` and `+0x168`, which return CPSR, are not counted.
#![no_std]

#[allow(unused_attributes, dead_code)]
#[path = "lib.rs"]
mod own_first;

use core::arch::{asm, global_asm};
use core::mem::MaybeUninit;
use core::panic::PanicInfo;
use core::ptr::{read_volatile, write_volatile};

use own_first::*;
use xm1_rtos_global_lock_component as _;
use xm1_trace_wire::own_first_progress as page;

struct Cpu;

impl Machine for Cpu {
    #[inline(always)]
    fn load_word(&self, at: GuestAddress) -> u32 {
        unsafe { read_volatile(at.0 as *const u32) }
    }

    #[inline(always)]
    fn load_byte(&self, at: GuestAddress) -> u8 {
        unsafe { read_volatile(at.0 as *const u8) }
    }

    #[inline(always)]
    fn store_word(&self, at: GuestAddress, value: u32) {
        unsafe { write_volatile(at.0 as *mut u32, value) }
    }

    #[inline(always)]
    fn cpsr(&self) -> Cpsr {
        let value: u32;
        unsafe { asm!("mrs {}, cpsr", out(reg) value, options(nomem, nostack, preserves_flags)) };
        Cpsr(value)
    }

    #[inline(always)]
    fn write_cpsr_control(&self, value: Cpsr) {
        unsafe { asm!("msr cpsr_c, {}", in(reg) value.0, options(nostack, preserves_flags)) };
    }

    #[inline(always)]
    fn debug_identity(&self) -> DebugIdentity {
        let value: u32;
        unsafe { asm!("mrc p14, 0, {}, c2, c0, 0", out(reg) value, options(nomem, nostack, preserves_flags)) };
        DebugIdentity(value)
    }
}

const WORDS: &DomainWords = &DOMAIN.words();

// `+0x1618`'s primary identity; the `mutant-core1-primary` mutant takes core 1's 0x8003 for it.
#[cfg(not(feature = "mutant-core1-primary"))]
macro_rules! core_identity {
    () => {
        "movw r0, #0x4003"
    };
}

#[cfg(feature = "mutant-core1-primary")]
macro_rules! core_identity {
    () => {
        "movw r0, #0x8003"
    };
}

/// The counter words through the uncached alias, as the wrappers' MOVW/MOVT halves.
const COUNTER_HIGH: u32 = (page::ALIAS | page::BASE) >> 16;
const fn counter_low(offset: u32) -> u32 {
    (page::ALIAS | page::BASE) + offset & 0xffff
}
const _: () = assert!(((page::ALIAS | page::BASE) + page::WINDOW_BYTES) >> 16 == COUNTER_HIGH);

#[no_mangle]
#[inline(never)]
#[link_section = ".text.slot_60"]
pub extern "C" fn xm1_rtos_own_first_slot_60() -> Flag {
    slot_60(&Cpu, WORDS)
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.slot_fc"]
pub extern "C" fn xm1_rtos_own_first_slot_fc(now: GuestAddress) -> ServiceStatus {
    slot_fc(&Cpu, WORDS, now)
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.slot_100"]
pub extern "C" fn xm1_rtos_own_first_slot_100(now: GuestAddress) -> ServiceStatus {
    slot_100(&Cpu, WORDS, now)
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.slot_128"]
pub extern "C" fn xm1_rtos_own_first_slot_128(id: GuestAddress) -> ServiceStatus {
    slot_128(&Cpu, WORDS, id)
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.slot_12c"]
pub extern "C" fn xm1_rtos_own_first_slot_12c(id: GuestAddress) -> ServiceStatus {
    slot_12c(&Cpu, WORDS, id)
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.slot_130"]
pub extern "C" fn xm1_rtos_own_first_slot_130() -> ServiceStatus {
    slot_130(&Cpu, WORDS)
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.slot_134"]
pub extern "C" fn xm1_rtos_own_first_slot_134() -> ServiceStatus {
    slot_134(&Cpu, WORDS)
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.slot_138"]
pub extern "C" fn xm1_rtos_own_first_slot_138() -> ServiceStatus {
    slot_138(&Cpu, WORDS)
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.slot_13c"]
pub extern "C" fn xm1_rtos_own_first_slot_13c() -> ServiceStatus {
    slot_13c(&Cpu, WORDS)
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.slot_148_body"]
pub extern "C" fn xm1_rtos_own_first_slot_148_body() -> Flag {
    let flag = slot_148(&Cpu, WORDS);
    #[cfg(feature = "mutant-context-inverted")]
    let flag = Flag::from_bool(flag == Flag(0));
    flag
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.slot_14c"]
pub extern "C" fn xm1_rtos_own_first_slot_14c() -> Flag {
    slot_14c(&Cpu)
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.slot_150"]
pub extern "C" fn xm1_rtos_own_first_slot_150() -> Flag {
    slot_150(&Cpu, WORDS)
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.slot_154"]
pub extern "C" fn xm1_rtos_own_first_slot_154() -> Flag {
    slot_154(&Cpu, WORDS)
}

#[cfg(not(feature = "no-core1"))]
#[no_mangle]
#[inline(never)]
#[link_section = ".text.slot_164"]
pub extern "C" fn xm1_rtos_own_first_slot_164() -> SavedIrqMask {
    slot_164(&Cpu)
}

#[cfg(not(feature = "no-core1"))]
#[no_mangle]
#[inline(never)]
#[link_section = ".text.slot_168"]
pub extern "C" fn xm1_rtos_own_first_slot_168(saved: SavedIrqMask) -> Cpsr {
    #[cfg(not(feature = "mutant-restore-keeps-mask"))]
    let restored = slot_168(&Cpu, saved);
    // The native mutant returns the restored value without writing CPSR, so I keeps its entry state.
    #[cfg(feature = "mutant-restore-keeps-mask")]
    let restored = Cpsr(saved.0 & 0x80 | Cpu.cpsr().0 & !0x80);
    restored
}

extern "C" {
    /// The `+0x148` entry branch, so that `+0x16c`'s own calls are counted as `+0x148` calls, as stock's are.
    fn xm1_rtos_own_first_slot_148() -> Flag;
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.slot_16c_body"]
pub extern "C" fn xm1_rtos_own_first_slot_16c_body() -> TaskId {
    slot_16c(
        || unsafe { xm1_rtos_own_first_slot_148() },
        || {
            let mut id = MaybeUninit::<TaskId>::uninit();
            if xm1_rtos_own_first_slot_128(GuestAddress(id.as_mut_ptr() as u32)) != ServiceStatus::OK {
                return None;
            }
            // +0x128 writes the id whenever it returns OK.
            Some(unsafe { id.assume_init() })
        },
    )
}

#[cfg(not(feature = "lock-leak-control"))]
macro_rules! target_148 {
    () => {
        "b xm1_k6_wrap_148"
    };
}
#[cfg(not(feature = "lock-leak-control"))]
macro_rules! target_16c {
    () => {
        "b xm1_k6_wrap_16c"
    };
}

// The lock-leak control keeps no `+0x148` or `+0x16c` counts: their wrappers' room holds the control routine.
#[cfg(feature = "lock-leak-control")]
macro_rules! target_148 {
    () => {
        "b xm1_rtos_own_first_slot_148_body"
    };
}
#[cfg(feature = "lock-leak-control")]
macro_rules! target_16c {
    () => {
        "b xm1_rtos_own_first_slot_16c_body"
    };
}

global_asm!(
    ".pushsection .text.slot_148, \"ax\", %progbits",
    ".arm",
    ".global xm1_rtos_own_first_slot_148",
    ".type xm1_rtos_own_first_slot_148, %function",
    "xm1_rtos_own_first_slot_148:",
    target_148!(),
    ".size xm1_rtos_own_first_slot_148, . - xm1_rtos_own_first_slot_148",
    ".popsection",
    ".pushsection .text.slot_16c, \"ax\", %progbits",
    ".arm",
    ".global xm1_rtos_own_first_slot_16c",
    ".type xm1_rtos_own_first_slot_16c, %function",
    "xm1_rtos_own_first_slot_16c:",
    target_16c!(),
    ".size xm1_rtos_own_first_slot_16c, . - xm1_rtos_own_first_slot_16c",
    ".popsection",
);

/// The lock-leak control's `+0x1620` call whose release it skips, counted in `own_first_progress::CONTROL`. A's
/// `+0x1620` runs on core 0 with I set (census), so the count needs no exclusive pair.
#[cfg(feature = "lock-leak-control")]
const LEAKED_RELEASE: u32 = 1000;

// The skipped call returns 0, as a committed release does.
#[cfg(feature = "lock-leak-control")]
global_asm!(
    ".pushsection .text.k6_release_control, \"ax\", %progbits",
    ".arm",
    ".global xm1_k6_release_control",
    ".type xm1_k6_release_control, %function",
    "xm1_k6_release_control:",
    "movw r12, #{control}",
    "movt r12, #{high}",
    "ldr r2, [r12]",
    "add r2, r2, #1",
    "str r2, [r12]",
    "movw r3, #{leaked}",
    "cmp r2, r3",
    "moveq r0, #0",
    "bxeq lr",
    "cmp r0, #0",
    "movweq r0, #0x804",
    "movteq r0, #0x400c",
    "b helper_release",
    ".size xm1_k6_release_control, . - xm1_k6_release_control",
    ".popsection",
    control = const counter_low(page::CONTROL),
    high = const COUNTER_HIGH,
    leaked = const LEAKED_RELEASE,
);

#[cfg(not(feature = "no-core1"))]
global_asm!(
    ".pushsection .text.slot_1618, \"ax\", %progbits",
    ".arm",
    ".global xm1_rtos_own_first_slot_1618",
    ".type xm1_rtos_own_first_slot_1618, %function",
    "xm1_rtos_own_first_slot_1618:",
    "mrc p14, 0, r1, c2, c0, 0",
    core_identity!(),
    "subs r0, r1, r0",
    "b xm1_k6_core_index",
    ".size xm1_rtos_own_first_slot_1618, . - xm1_rtos_own_first_slot_1618",
    ".popsection",
);

// The `k6-no-core1` control: the three entries core 1 reaches keep loader A's stock words (`[0x41140,0x4118c)` and
// `[0x412bc,0x412cc)`, whose BL reaches the stock leaf 0x427b8 from 0x412c4).
#[cfg(feature = "no-core1")]
global_asm!(
    ".pushsection .text.slot_164, \"ax\", %progbits",
    ".global xm1_rtos_own_first_slot_164",
    ".type xm1_rtos_own_first_slot_164, %function",
    "xm1_rtos_own_first_slot_164:",
    ".word 0xe52db004, 0xe28db000, 0xe10f0000, 0xe3801080, 0xe121f001, 0xe2000080, 0xe28bd000, 0xe8bd0800, 0xe12fff1e",
    ".size xm1_rtos_own_first_slot_164, . - xm1_rtos_own_first_slot_164",
    ".popsection",
    ".pushsection .text.slot_168, \"ax\", %progbits",
    ".global xm1_rtos_own_first_slot_168",
    ".type xm1_rtos_own_first_slot_168, %function",
    "xm1_rtos_own_first_slot_168:",
    ".word 0xe52db004, 0xe28db000, 0xe2000080, 0xe10f1000, 0xe3c11080, 0xe1800001, 0xe121f000, 0xe28bd000, 0xe8bd0800, 0xe12fff1e",
    ".size xm1_rtos_own_first_slot_168, . - xm1_rtos_own_first_slot_168",
    ".popsection",
    ".pushsection .text.slot_1618, \"ax\", %progbits",
    ".global xm1_rtos_own_first_slot_1618",
    ".type xm1_rtos_own_first_slot_1618, %function",
    "xm1_rtos_own_first_slot_1618:",
    ".word 0xe92d4800, 0xe28db004, 0xeb00053b, 0xe8bd8800",
    ".size xm1_rtos_own_first_slot_1618, . - xm1_rtos_own_first_slot_1618",
    ".popsection",
);

// The count of the word at r12, from the load through the store; the label after the load is
// `<wrapper>_resume`. The `mutant-plain-count` control loads and stores without the exclusive pair.
#[cfg(not(feature = "mutant-plain-count"))]
macro_rules! count {
    ($resume:expr) => {
        concat!(
            "1: ldrex r2, [r12]\n",
            ".global ", $resume, "\n",
            $resume, ":\n",
            "add r2, r2, #1\n",
            "strex r3, r2, [r12]\n",
            "cmp r3, #0\n",
            "bne 1b"
        )
    };
}

#[cfg(feature = "mutant-plain-count")]
macro_rules! count {
    ($resume:expr) => {
        concat!("ldr r2, [r12]\n", ".global ", $resume, "\n", $resume, ":\n", "add r2, r2, #1\n", "str r2, [r12]")
    };
}

// `+0x1618` past its entry's identity test (flags from `subs r0, rIdentity, #0x4003`): 1 and no store elsewhere, 0
// and one count on core 0.
#[cfg(not(feature = "no-core1"))]
global_asm!(
    ".pushsection .text.k6_core_index, \"ax\", %progbits",
    ".arm",
    ".global xm1_k6_core_index",
    ".type xm1_k6_core_index, %function",
    "xm1_k6_core_index:",
    "movne r0, #1",
    "bxne lr",
    "movw r12, #{core_index}",
    "movt r12, #{high}",
    count!("xm1_k6_core_index_resume"),
    "bx lr",
    ".size xm1_k6_core_index, . - xm1_k6_core_index",
    ".popsection",
    core_index = const counter_low(page::CORE_INDEX),
    high = const COUNTER_HIGH,
);

/// One counting wrapper: on identity 0x4003 the counter at `offset` is counted on the way to `body`.
macro_rules! wrapper {
    ($wrapper:literal, $body:literal, $offset:expr) => {
        global_asm!(
            concat!(".pushsection .text.k6_wrap_", $wrapper, ", \"ax\", %progbits"),
            ".arm",
            concat!(".global xm1_k6_wrap_", $wrapper),
            concat!(".type xm1_k6_wrap_", $wrapper, ", %function"),
            concat!("xm1_k6_wrap_", $wrapper, ":"),
            "mrc p14, 0, r3, c2, c0, 0",
            "movw r2, #0x4003",
            "cmp r3, r2",
            concat!("bne ", $body),
            "movw r12, #{low}",
            "movt r12, #{high}",
            count!(concat!("xm1_k6_wrap_", $wrapper, "_resume")),
            concat!("b ", $body),
            concat!(".size xm1_k6_wrap_", $wrapper, ", . - xm1_k6_wrap_", $wrapper),
            ".popsection",
            low = const counter_low($offset),
            high = const COUNTER_HIGH,
        );
    };
}

#[cfg(not(feature = "lock-leak-control"))]
wrapper!("148", "xm1_rtos_own_first_slot_148_body", page::CONTEXT);
#[cfg(not(feature = "lock-leak-control"))]
wrapper!("16c", "xm1_rtos_own_first_slot_16c_body", page::TASK_ID);

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    loop {}
}
