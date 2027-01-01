//! The cases of the block at `0xfff11000`.
use super::*;

const RESET: u32 = 0xee8e88;
const STOP: u32 = 0xee8eb8;
const CONFIGURE: u32 = 0xee9248;
const PREPARE: u32 = 0xee9280;
const START: u32 = 0xee92d0;
const TELEMETRY: u32 = 0x169_b3b4;
/// Stock's selections for each of its fourteen readouts.
const SELECTIONS: [u32; 2] = [2, 4];

fn stored(state: &mut State, word: usize, value: u32) { if word == 0 && value & 1 == 0 { state.waiting.insert(0, 0); } }
pub(super) const UNIT: Block = Block {
    unit: &[(0x6707a0, 0x670810), (0x670860, 0x671118), (0x671204, 0x671300), (0x671450, 0x6717d0), (0x671934, 0x671994), (0x6719e0, 0x671aa8), (0xee8e88, 0xee92e4)],
    registers: 0xfff1_1000,
    size: 0x1000,
    state: &[],
    record: None,
    calls: &[],
    reply: entered,
    counts: None,
    silent: &[],
    memory: &[],
    // Zeros in the image: stock's copy of its tables, the owned telemetry.
    held: &[(TELEMETRY, &[0; 16])],
    start_up: 0,
    open: 0,
    start: 0,
    without_result: &[RESET, STOP, CONFIGURE, PREPARE, START],
    answers_alone: &[],
    reports_and_goes_on: &[],
    routes: &[],
    reads_less: &[],
    stops_halfway: &[],
    // Task 47 alone uses the block.
    one_writer: |_| true,
    shown: |_| u32::MAX,
    stored,
    settle: |registers, word| registers[word] |= 1,
    resting: &[],
    pending: |_, _| {},
    telemetry: TELEMETRY,
    tables: true,
    scenarios,
    different,
    leftovers: (|_| Ok(Vec::new()), &[]),
};

fn configure() -> Step { Step::Call(CONFIGURE, vec![Argument::Block(SELECTIONS.to_vec())]) }
fn scenarios() -> Vec<Vec<Step>> {
    [0, 1, 5, 40].map(|ready| {
        let mut steps = vec![Step::Device(Answers { ready: Some(ready), ..PROMPT })];
        for seed in [0, u32::MAX].into_iter().chain(1..30) {
            for asked in [call(RESET, &[]), call(STOP, &[]), configure(), call(PREPARE, &[]), call(START, &[])] { steps.extend([Step::Registers(seed), asked]); }
            // Start-up, then a change of the readout.
            steps.extend([Step::Registers(seed), call(PREPARE, &[]), configure(), call(START, &[]), call(STOP, &[]), configure(), call(START, &[]), call(RESET, &[]), call(STOP, &[])]);
        }
        steps
    }).into()
}
/// Where the owned unit differs from stock: a reset that never ends. The next call
/// finds it over.
fn different(guest: &mut Guest) -> Result<()> {
    let late = Answers { ready: Some(100), ..PROMPT };
    expect(guest, "a slow reset", vec![Step::Device(late), call(START, &[]), call(RESET, &[])], &[(0, stores(&[(0, 3)])), (0, stores(&[(0, 2)]))], [0, 0])?;
    expect(guest, "a reset that never ends", vec![Step::Device(NEVER), call(START, &[]), call(RESET, &[]), call(STOP, &[])], &[(0, stores(&[(0, 2)])), (0, stores(&[(0, 1)]))], [0, 1])
}
