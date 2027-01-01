//! The cases of the parameter registers at `0xfff19000`.
use super::*;

const SNAPSHOT: u32 = 0x14c_6b24;
const PACKERS: [u32; 15] = [0x6913a8, 0x69191c, 0x691e28, 0x691f74, 0x692190, 0x6923d0, 0x6926e0, 0x692a88, 0x692b8c, 0x692ce8, 0x692e14, 0x69322c, 0x693390, 0x6934dc, 0x693aec];
const RELEASE_USES: u32 = 0xd5d268;
const RELEASE_PARAMETERS: u32 = 0xd5d27c;
const CHOOSE: u32 = 0xd5dfd4;
const CLEAR_DONE: u32 = 0xd5e1b8;
const PACK_DONE: u32 = 0xd5e1d4;
const WRITE_DONE: u32 = 0xd5e1f4;
const ASK_FIRST: u32 = 0xd5e240;
/// The parts, with `0xd5e284` for the window among them.
const PARTS: [u32; 16] = [0xd5e208, 0xd5e258, 0xd5e284, 0xd5e2d4, 0xd5e310, 0xd5e33c, 0xd5e368, 0xd5e394, 0xd5e3c0, 0xd5e3ec, 0xd5e418, 0xd5e444, 0xd5e474, 0xd5e4a0, 0xd5e50c, 0xd5e538];
const CONFIGURATION_WORDS: usize = 90;
/// Where a scan's configuration lies in the controller's block, in words.
const IN_BLOCK: usize = 0x101c / 4;
/// The controller's configuration, then the request.
const REQUEST: usize = 0x200;
const REQUEST_BYTES: usize = 0x44;

const EVERY: &[u32] = &[
    0x6913a8, 0x69191c, 0x691e28, 0x691f74, 0x692190, 0x6923d0, 0x6926e0, 0x692a88, 0x692b8c, 0x692ce8, 0x692e14, 0x69322c, 0x693390, 0x6934dc, 0x693aec,
    0xd5d268, 0xd5d27c, 0xd5dfd4, 0xd5e1b8, 0xd5e1d4, 0xd5e1f4, 0xd5e208, 0xd5e240, 0xd5e258, 0xd5e284, 0xd5e2d4, 0xd5e310, 0xd5e33c, 0xd5e368, 0xd5e394, 0xd5e3c0, 0xd5e3ec, 0xd5e418, 0xd5e444, 0xd5e474, 0xd5e4a0, 0xd5e50c, 0xd5e538,
];
pub(super) const UNIT: Block = Block {
    unit: &[(0x6913a8, 0x693c94), (0x693df8, 0x6942e4), (0xda21cc, 0xda24b4), (0xd5d268, 0xd5d294), (0xd5dfd4, 0xd5dfec), (0xd5e1b8, 0xd5e564)],
    registers: 0xfff1_9000,
    size: 0x1000,
    state: &[],
    record: None,
    calls: &[
        (0xda1b4c, 1), (0xda1d48, 2), (0xd64850, 2), (0xd6415c, 5),
        (0xd64424, 2), (0xd64800, 2), (0xd64914, 2), (0xd649b4, 2), (0xd64b5c, 2), (0xd656ac, 2), (0xd653e8, 2), (0xd6541c, 2), (0xd65524, 2), (0xd655f4, 2), (0xd6579c, 2), (0xd65834, 2), (0xd658a0, 2), (0xd659bc, 2), (0xd65ce4, 2), (0xd65e90, 2), (0xd65ee8, 2), (0xd65f94, 2), (0xd660fc, 2), (0xd662a0, 2), (0xd663e0, 2),
    ],
    reply: entered,
    counts: None,
    silent: &[],
    memory: &[(SNAPSHOT, 0x180)],
    held: &[],
    start_up: 0,
    open: 0,
    start: 0,
    without_result: EVERY,
    answers_alone: &[],
    reports_and_goes_on: &[],
    routes: &[],
    reads_less: &[],
    stops_halfway: &[],
    one_writer: |_| true,
    shown: |_| u32::MAX,
    stored: |_, _, _| {},
    settle: |_, _| {},
    resting: &[],
    pending: |_, _| {},
    // Nothing here refuses or waits.
    telemetry: END + 0x3000,
    tables: true,
    scenarios,
    different: |_| Ok(()),
    leftovers: (|_| Ok(Vec::new()), &[]),
};

/// Bytes of a configuration, most at the ends of what a field takes, as a byte or as a halfword.
fn configuration(dice: &mut Dice, words: usize) -> Vec<u32> {
    const BYTES: [u8; 20] = [0, 1, 2, 3, 0x0f, 0x10, 0x1f, 0x20, 0x21, 0x2d, 0x2e, 0x3f, 0x40, 0x51, 0x52, 0x7f, 0x80, 0x81, 0xfe, 0xff];
    const HALVES: [u16; 24] = [0, 1, 0xff, 0x100, 0x101, 0x1ff, 0x200, 0x3ff, 0x400, 0x7ff, 0x800, 0xfff, 0x1000, 0x1fff, 0x2000, 0x3fff, 0x4000, 0x7fff, 0x8000, 0xe000, 0xefff, 0xf000, 0xfe00, 0xffff];
    let half = |dice: &mut Dice| match dice.below(4) { 0 | 1 => dice.of(&HALVES), 2 => u16::from_le_bytes([dice.of(&BYTES), dice.of(&BYTES)]), _ => dice.word() as u16 };
    (0..words).map(|_| u32::from(half(dice)) << 16 | u32::from(half(dice))).collect()
}
fn scenarios() -> Vec<Vec<Step>> {
    let mut dice = Dice(0x7a11_4e55_0b1a_2c3d);
    let mut all: Vec<Vec<Step>> = PACKERS.iter().map(|packer| (0..400).flat_map(|seed| {
        [Step::Registers(seed), Step::Call(*packer, vec![Argument::Word(SNAPSHOT), Argument::Block(configuration(&mut dice, CONFIGURATION_WORDS))])]
    }).collect()).collect();
    let mut done: Vec<u32> = (0..32).map(|bit| 1 << bit).chain([0, u32::MAX, 0x7fff_0000]).collect();
    done.extend((0..100).map(|_| dice.word()));
    let block = |dice: &mut Dice| [vec![0x5a5a_5a5a; IN_BLOCK], configuration(dice, CONFIGURATION_WORDS)].concat();
    all.push(done.iter().enumerate().flat_map(|(seed, done)| {
        [Step::Registers(seed as u32), Step::Call(PACK_DONE, vec![Argument::Block(block(&mut dice)), Argument::Word(*done)]), Step::Call(WRITE_DONE, vec![Argument::Block(vec![1]), Argument::Word(*done)])]
    }).collect());
    let mut asked = Vec::new();
    for _ in 0..60 {
        for part in PARTS {
            let mut both = (0..(REQUEST + REQUEST_BYTES) / 4).map(|_| dice.word()).collect::<Vec<_>>();
            for word in &mut both[REQUEST / 4..REQUEST / 4 + 5] { *word = u32::from_le_bytes([0; 4].map(|_: u8| dice.of(&[0, 1, 1, 2, 0xff]))); }
            asked.push(Step::Call(part, vec![Argument::Block(both), Argument::Word(BLOCK + REQUEST as u32)]));
        }
    }
    asked.extend([0, 1, 0xff].map(|value| Step::Call(ASK_FIRST, vec![Argument::Word(value), Argument::Block(vec![0x5a5a_5a5a; REQUEST_BYTES / 4])])));
    asked.extend([Step::Call(CLEAR_DONE, vec![Argument::Block(vec![0x7ffe_0000])]), call(RELEASE_USES, &[0x522]), call(RELEASE_PARAMETERS, &[]), call(CHOOSE, &[0x0123_4000, 0x0234_5000])]);
    all.push(asked);
    all
}
