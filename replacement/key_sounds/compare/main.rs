//! `key-sounds-image-compare MEMORY ELF SEED [CHECK=COUNT ...]`: the answer the UI gets from the image, and from stock once its
//! sound task has the request.

use std::process::ExitCode;

use stock_compare::{Fault, PlacedCheck, Random, Requests, Stock};

const CHECKS: [PlacedCheck<Fault>; 1] = [("requests", requests_check, 1000)];

const REQUEST: u32 = 0x006e_62a0;
const POST: u32 = 0x0072_503c;
const CURRENT_TASK: u32 = 0x0072_3cb8;
/// No device of the camera: calls are stored here.
const LOG: u32 = 0xfff7_0000;
const DONE: u32 = 0x7001_3000;

fn prepare(stock: &mut Stock) {
    stock.add_devices(LOG);
    stock.answer(CURRENT_TASK, 1);
    stock.log_calls(DONE, LOG);
    // The sound task's answer, at the post: push {r4, lr}; ldr r1, [r1, #8]; ldrh r0, [r1, #8]; ldr r3, [r1, #12]; blx r3
    // mov r0, #0; pop {r4, pc}
    stock.write_words(POST, &[0xe92d_4010, 0xe591_1008, 0xe1d1_00b8, 0xe591_300c, 0xe12f_ff33, 0xe3a0_0000, 0xe8bd_8010]);
}

fn run(machine: &Stock, arguments: &[u32; 4]) -> Result<Requests, Fault> {
    let answer = machine.call(REQUEST, arguments)?;
    let mut seen = vec![vec![answer]];
    seen.extend(machine.take_writes().into_iter().map(|write| vec![write.address, write.value]));
    Ok(seen)
}

fn requests_check(random: &mut Random, stock: &Stock, owned: &Stock) -> stock_compare::Case<Fault> {
    let arguments = [random.below(23), random.below(4), random.below(0x1_0000), DONE];
    stock_compare::Case { input: format!("{arguments:x?}"), owned: run(owned, &arguments), stock: run(stock, &arguments) }
}

fn main() -> ExitCode {
    stock_compare::run_placed(&CHECKS, prepare)
}
