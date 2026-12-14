use core::arch::{global_asm, naked_asm};

use super::DescriptorAddress;

#[derive(Clone, Copy)]
#[repr(u32)]
pub(super) enum Phase {
    Setup = 0,
    Root = 1,
    Callback = 2,
    Idle = 3,
    Secondary = 4,
}

#[repr(u32)]
pub(super) enum Kind {
    PhaseEntry = 1,
    PhaseReturn = 2,
    ModeBegin = 3,
    ModeReturn = 4,
    ClearBegin = 5,
    VoidReturn = 6,
    InstallBegin = 7,
    InstallReturn = 8,
    Terminal = 9,
    SubmitBegin = 10,
    SubmitReturn = 11,
}

#[repr(u32)]
pub(super) enum TerminalCause {
    InstallerNonzero = 1,
}

#[repr(transparent)]
struct Tag(u32);

const A_ROWS: usize = 18;
const B_ROWS: usize = 8;

extern "C" {
    static XM1_STARTUP_SD_A: u8;
    static XM1_STARTUP_SD_B: u8;
}

global_asm!(
    ".pushsection .startup_sd.lane_a, \"aw\", %progbits",
    ".balign 32",
    ".global XM1_STARTUP_SD_A",
    ".type XM1_STARTUP_SD_A, %object",
    "XM1_STARTUP_SD_A:",
    ".zero {a_bytes}",
    ".size XM1_STARTUP_SD_A, . - XM1_STARTUP_SD_A",
    ".popsection",
    ".pushsection .startup_sd.lane_b, \"aw\", %progbits",
    ".balign 32",
    ".global XM1_STARTUP_SD_B",
    ".type XM1_STARTUP_SD_B, %object",
    "XM1_STARTUP_SD_B:",
    ".zero {b_bytes}",
    ".size XM1_STARTUP_SD_B, . - XM1_STARTUP_SD_B",
    ".popsection",
    ".pushsection .startup_sd.identity, \"a\", %progbits",
    ".balign 32",
    ".global XM1_STARTUP_SD_IDENTITY",
    ".type XM1_STARTUP_SD_IDENTITY, %object",
    "XM1_STARTUP_SD_IDENTITY:",
    ".ascii \"XM1SDDSP\"",
    ".long 1, 1",
    ".zero 16",
    ".size XM1_STARTUP_SD_IDENTITY, . - XM1_STARTUP_SD_IDENTITY",
    ".popsection",
    a_bytes = const (A_ROWS + 1) * 32,
    b_bytes = const (B_ROWS + 1) * 32,
);

#[inline(always)]
pub(super) unsafe fn record(d: DescriptorAddress, phase: Phase, kind: Kind, a: u32, b: u32) {
    unsafe { xm1_startup_sd_record(d, Tag((phase as u32) * 256 + kind as u32), a, b) };
}

#[unsafe(naked)]
#[no_mangle]
unsafe extern "C" fn xm1_startup_sd_record(_: DescriptorAddress, _: Tag, _: u32, _: u32) {
    naked_asm!(
        "movw r12, #0x3424",
        "movt r12, #0x4006",
        "cmp r0, r12",
        "beq .Lcontext_a",
        "movw r12, #0x33e4",
        "movt r12, #0x400f",
        "cmp r0, r12",
        "bne .Lreturn",
        "ldr r0, [r0, #40]",
        "mov r12, r1, lsr #8",
        "cmp r12, #{secondary}",
        "beq .Lphase_b4",
        "cmp r12, #{callback}",
        "bne .Lreturn",
        "movw r12, #0x0a6c",
        "b .Lsite_b",
        ".Lphase_b4:",
        "movw r12, #0x0af0",
        ".Lsite_b:",
        "movt r12, #0xd",
        "cmp r0, r12",
        "bne .Lreturn",
        "and r12, r1, #255",
        "cmp r12, #{entry}",
        "moveq r2, r0",
        "movw r12, :lower16:{lane_b}",
        "movt r12, :upper16:{lane_b}",
        "orr r12, r12, #0x40000000",
        "ldr r0, [r12]",
        "cmp r0, #{b_rows}",
        "b .Lbounded",
        ".Lcontext_a:",
        "ldr r0, [r0, #40]",
        "mov r12, r1, lsr #8",
        "cmp r12, #{setup}",
        "beq .Lphase_a0",
        "cmp r12, #{root}",
        "beq .Lphase_a1",
        "cmp r12, #{idle}",
        "beq .Lphase_a3",
        "cmp r12, #{callback}",
        "bne .Lreturn",
        "movw r12, #0x0a6c",
        "b .Lsite_a",
        ".Lphase_a0:",
        "movw r12, #0x0a00",
        "b .Lsite_a",
        ".Lphase_a1:",
        "movw r12, #0x0a38",
        "b .Lsite_a",
        ".Lphase_a3:",
        "movw r12, #0x0a40",
        ".Lsite_a:",
        "movt r12, #4",
        "cmp r0, r12",
        "bne .Lreturn",
        "and r12, r1, #255",
        "cmp r12, #{entry}",
        "moveq r2, r0",
        "movw r12, :lower16:{lane_a}",
        "movt r12, :upper16:{lane_a}",
        "orr r12, r12, #0x40000000",
        "ldr r0, [r12]",
        "cmp r0, #{a_rows}",
        ".Lbounded:",
        "bhs .Lfull",
        "add r0, r0, #1",
        "add r0, r12, r0, lsl #5",
        "movw r12, #0x1000",
        "movt r12, #0xfff9",
        "ldr r12, [r12]",
        "str r1, [r0, #4]",
        "str r12, [r0, #8]",
        "str r2, [r0, #12]",
        "str r3, [r0, #16]",
        "movw r12, :lower16:{lane_a}",
        "movt r12, :upper16:{lane_a}",
        "orr r12, r12, #0x40000000",
        "sub r1, r0, r12",
        "cmp r1, #{a_row_limit}",
        "bls .Lcommit",
        "movw r12, :lower16:{lane_b}",
        "movt r12, :upper16:{lane_b}",
        "orr r12, r12, #0x40000000",
        "sub r1, r0, r12",
        ".Lcommit:",
        "mov r1, r1, lsr #5",
        "dmb sy",
        "str r1, [r0]",
        "dmb sy",
        "str r1, [r12]",
        "bx lr",
        ".Lfull:",
        "ldr r0, [r12, #4]",
        "adds r0, r0, #1",
        "bcs .Lreturn",
        "str r0, [r12, #4]",
        ".Lreturn:",
        "bx lr",
        setup = const Phase::Setup as u32,
        root = const Phase::Root as u32,
        callback = const Phase::Callback as u32,
        idle = const Phase::Idle as u32,
        secondary = const Phase::Secondary as u32,
        entry = const Kind::PhaseEntry as u32,
        lane_a = sym XM1_STARTUP_SD_A,
        lane_b = sym XM1_STARTUP_SD_B,
        a_rows = const A_ROWS,
        b_rows = const B_ROWS,
        a_row_limit = const A_ROWS * 32,
    );
}
