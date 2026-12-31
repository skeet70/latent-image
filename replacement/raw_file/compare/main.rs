//! `raw-file-compare MEMORY SEED [CHECK=COUNT ...]`: stock's reader of the record in a RAF and the owned one, on the same block.

use std::process::ExitCode;

use stock_compare::{Check, Random, Stock};
use xm1_raw_file::{Saved, RECORD_BYTES, TAG_BLOCK_BYTES};

type Case = stock_compare::Case<()>;

const CHECKS: [Check<()>; 1] = [("restore", restore, 1000)];

const BLOCK: u32 = 0x7001_0000;
const RECORD: u32 = 0x7002_0000;
const END: u32 = 0x7003_0000;
const REFUSED: u32 = 3;
const READER: (u32, u32) = (0x00eb_f680, 0x00eb_f880);

fn prepare(stock: &mut Stock) {
    // Current task and diagnostic text.
    for call in [0x0072_3cb8, 0x0072_6658] {
        stock.answer(call, 0);
    }
    stock.cover(READER.0, READER.1);
}

fn restore(random: &mut Random, stock: &Stock) -> Case {
    let mut block: Vec<u8> = (0..TAG_BLOCK_BYTES).map(|_| random.below(256) as u8).collect();
    block[..4].copy_from_slice(&10u32.to_be_bytes());
    let mut at = 4;
    for (tag, length) in [(0x100u16, 4u16), (0x110, 4), (0x111, 4), (0x112, 4), (0x113, 4), (0x130, 4), (0x131, 36), (0x141, 4), (0x9650, 4), (0xc000, 21_952)] {
        block[at..at + 2].copy_from_slice(&tag.to_be_bytes());
        block[at + 2..at + 4].copy_from_slice(&length.to_be_bytes());
        at += 4 + usize::from(length);
    }
    let value = TAG_BLOCK_BYTES - 21_952;
    let version = random.pick(&[0, 1, 1, 1, 1, 1, 2, 0xff]);
    block[value + 3] = version;
    let length = random.pick(&[0x23a8, 0x23a8, 0x23a8, 0x23a8, 0x23a4, 0x23b0]);
    block[value + 4 + 0x2f0 + 0x1298..][..4].copy_from_slice(&u32::to_le_bytes(length));
    let before: Vec<u8> = (0..RECORD_BYTES).map(|_| random.below(256) as u8).collect();

    let answer = |record: Option<&[u8]>| match record {
        Some(record) => vec![vec![0], record.iter().map(|&byte| byte.into()).collect()],
        None => vec![vec![REFUSED]],
    };
    let mut record: Box<[u8; RECORD_BYTES]> = before.clone().into_boxed_slice().try_into().unwrap();
    let owned = Saved::find(block[..].try_into().unwrap()).map(|saved| saved.restore(&mut record)).ok();
    let owned = answer(owned.map(|()| &record[..]));

    let run = || {
        stock.write(BLOCK, &block);
        stock.write(RECORD, &before);
        let status = stock.call(0x00eb_f680, &[RECORD, BLOCK, END])?;
        Ok(if status == 0 { answer(Some(&stock.bytes(RECORD, RECORD_BYTES))) } else { vec![vec![status]] })
    };
    Case { input: format!("version {version} length {length:#x}"), owned: Ok(owned), stock: run() }
}

fn main() -> ExitCode {
    stock_compare::run(&CHECKS, prepare)
}
