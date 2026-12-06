//! The SD RAM image swap on a synthetic boot ROM. Its low view selects DRAM at 0, so the next
//! fetch, at `HANDOFF`, comes from DRAM; the swap happens at that entry and the image continues.

use fujimod_xm1::machine::Machine;
use fujimod_xm1::run::{self, RunDocument, ValidatedUpdate};
use fujimod_xm1::sd_ram_image::{NandCommand, PRELOADED_FLAG, RamImage, Substitution};

const RUN: &[u8] = include_bytes!("../data/xm1-150.json");
const ROM_BYTES: usize = 16384;
const HANDOFF: u32 = 0x10;
const MARK: u64 = 0x1000;
const MARK_VALUE: u32 = 0x5a5a;
const IMAGE_BYTES: usize = 0x61c400;

fn place(bytes: &mut [u8], offset: usize, words: &[u32]) {
    for (index, word) in words.iter().enumerate() {
        bytes[offset + 4 * index..offset + 4 * index + 4].copy_from_slice(&word.to_le_bytes());
    }
}

fn rom() -> Vec<u8> {
    let mut rom = vec![0; ROM_BYTES];
    place(&mut rom, 0, &[
        0xe308_1000, // movw r1, #0x8000
        0xe34f_1ff9, // movt r1, #0xfff9
        0xe3a0_2001, // mov r2, #1
        0xe581_2008, // str r2, [r1, #8]: DRAM at 0
    ]);
    rom
}

/// At `HANDOFF` jumps to 0, which marks `MARK`, optionally issues a NAND program command and spins.
fn image(program: bool) -> RamImage {
    let mut bytes = vec![0; IMAGE_BYTES];
    let mut code: Vec<u32> = vec![
        0xe301_1000, // movw r1, #0x1000
        0xe305_2a5a, // movw r2, #0x5a5a
        0xe581_2000, // str r2, [r1]
    ];
    if program {
        code.extend([
            0xe302_3008, // movw r3, #0x2008
            0xe34f_3ff5, // movt r3, #0xfff5
            0xe302_4362, // movw r4, #0x2362
            0xe340_4080, // movt r4, #0x80
            0xe583_4000, // str r4, [r3]
        ]);
    }
    code.push(0xeaff_fffe); // b .
    place(&mut bytes, 0x100, &code);
    place(&mut bytes, HANDOFF as usize, &[0xe3a0_0c01, 0xe1a0_f000]); // mov r0, #0x100; mov pc, r0
    place(&mut bytes, PRELOADED_FLAG as usize, &[1]);
    RamImage::new(bytes).unwrap()
}

fn machine() -> Machine {
    fujimod_emulator_exr2_board::register_board_builder();
    fujimod_emulator_models::register();
    let document = RunDocument::parse(RUN).unwrap();
    let update = ValidatedUpdate(vec![0xff; document.update_flash_offset + 2048]);
    let mut session = run::open(&document, &update, &rom()).unwrap();
    session.board.set_execution_policy(document.execution_policy.into()).unwrap();
    Machine::new(document, session).unwrap()
}

/// A fresh directory for one test's receipt and RAM dump.
fn receipt_directory(name: &str) -> std::path::PathBuf {
    let directory = std::env::temp_dir().join(format!("sd-ram-image-{name}-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    directory
}

#[test]
fn the_swapped_image_runs_from_the_handoff_with_the_power_hold_set() {
    let mut machine = machine();
    let mut open = Substitution::begin_at(&mut machine, &image(false), HANDOFF).unwrap();
    let swap = open.swap().unwrap();
    assert!(swap.handoff_instructions > 0);
    assert!(swap.hold_after_swap.held);
    machine.run(10_000);
    machine.require_running().unwrap();
    assert_eq!(machine.word(MARK).unwrap(), MARK_VALUE);
    open.stop(&machine);
    assert!(open.commands().none_mutating());
    let directory = receipt_directory("swap");
    let passed = open.finish(&machine, &directory.join("sd-ram-image.json")).unwrap();
    let dump = std::fs::read(directory.join("ram-at-finish.bin")).unwrap();
    std::fs::remove_dir_all(&directory).unwrap();
    assert!(passed);
    let mut expected = image(false).bytes().to_vec();
    expected[MARK as usize..MARK as usize + 4].copy_from_slice(&MARK_VALUE.to_le_bytes());
    assert!(dump == expected, "the dump is the image with the one word the image wrote");
}

#[test]
fn a_nand_program_command_after_the_swap_fails_the_receipt() {
    let mut machine = machine();
    let mut open = Substitution::begin_at(&mut machine, &image(true), HANDOFF).unwrap();
    machine.run(10_000);
    assert_eq!(machine.word(MARK).unwrap(), MARK_VALUE);
    open.stop(&machine);
    let mutating = &open.commands().mutating;
    assert_eq!(mutating.len(), 1);
    assert_eq!((mutating[0].command, mutating[0].value), (NandCommand::Program, 0x80_2362));
    let directory = receipt_directory("program");
    let passed = open.finish(&machine, &directory.join("sd-ram-image.json")).unwrap();
    std::fs::remove_dir_all(&directory).unwrap();
    assert!(!passed);
}
