//! The cases of the level block at `0xfff28000`.
use super::*;

const ACQUIRE: u32 = 0x684eb4;
const RELEASE: u32 = 0x685004;
const RESET: u32 = 0x685100;
const POINTS: u32 = 0x6866d4;
const ROTATED: u32 = 0x688730;
const TABLES: [u32; 2] = [0x6889f0, 0x688c44];
/// Entries whose settings stock never asks for. The owned unit refuses them.
const UNUSED: [u32; 8] = [0x685a84, 0x68604c, 0x686308, 0x686904, 0x6873b8, 0x687474, 0x68752c, 0x6879a8];
/// The block of a request that points to more words, in the same block from here.
const MORE: usize = 16;
const AT: u32 = BLOCK + 4 * MORE as u32;

const CONTROL: usize = 0;
const RESET_DONE: u32 = 1 << 28;
fn stored(state: &mut State, word: usize, value: u32) { if word == CONTROL && value & RESET_DONE == 0 { state.waiting.insert(CONTROL, 0); } }
pub(super) const UNIT: Block = Block {
    unit: &[(0x684eb4, 0x688e7c)],
    registers: 0xfff2_8000,
    size: 0x4000,
    state: &[(0x68_8e70, 12)],
    record: Some(0x82_0f88),
    calls: &[],
    reply: entered,
    counts: None,
    silent: &[],
    memory: &[],
    held: &[(0x82_0f88, &[6, 0x5b, 0xffff, 1])],
    // The block has neither a start-up nor channels.
    start_up: 0,
    open: 0,
    start: 0,
    without_result: &[],
    answers_alone: &[],
    reports_and_goes_on: &[],
    routes: &[],
    reads_less: &[],
    stops_halfway: &[],
    // The list of places, whose last one is marked when the others stand.
    one_writer: |offset| (0x100..0x1100).contains(&offset),
    shown: |_| u32::MAX,
    stored,
    settle: |registers, word| registers[word] |= RESET_DONE,
    resting: &[CONTROL],
    pending: |_, _| {},
    telemetry: 0x68_8e70,
    tables: false,
    scenarios,
    different,
    leftovers: (|_| Ok(Vec::new()), &[]),
};

fn shapes() -> Vec<Shape> {
    let session = |entry: u32, fields: Vec<Field>| Shape { entry, lead: vec![Lead::Session], fields };
    let coordinates = |count: usize| vec![half(0, 0x1fff); count];
    let steps = || vec![byte(0x3f); 2];
    let mut shapes = vec![
        session(RESET, vec![]),
        session(0x685598, vec![to(1), to(1)]),
        session(0x68577c, vec![to(3), to(1)]),
        session(0x685b94, coordinates(3)),
        session(0x685dd0, vec![half(0, 15), half(0, 15), byte(5), byte(11)]),
        session(0x686560, vec![to(1)]),
        session(0x686b54, coordinates(4)),
        session(0x686e10, [vec![Field { bytes: 4, taken: vec![0, 1, 0x5_5555, 0xf_fffe, 0xf_ffff], refused: vec![0x10_0000, u32::MAX] }, half(0, 0x3fff)], coordinates(4), vec![half(0, 0x3fff); 4]].concat()),
        session(0x687ef0, vec![to(1), any(1)]),
        session(0x688098, [coordinates(2), vec![any(4), any(4)], steps(), coordinates(1)].concat()),
        session(0x6882f4, [vec![any(4)], coordinates(2), vec![half(0, 0x7ff); 2], steps()].concat()),
    ];
    shapes.extend([0x685208, 0x6852ec, 0x6853d0, 0x6854b4].map(|entry| session(entry, vec![to(2)])));
    shapes.extend([(0x6856cc, 2), (0x6858e0, 2), (0x68661c, 1), (0x687fc8, 2)].map(|(entry, words)| session(entry, vec![any(4); words])));
    shapes
}

/// A request whose first words are `head` and that finds `more` at `AT`.
fn pointing(entry: u32, head: &[u32], more: Vec<u32>) -> Step {
    let mut block = head.to_vec();
    block.resize(MORE, 0x5a5a_5a5a);
    block.extend(more);
    Step::Call(entry, vec![Argument::Session, Argument::Block(block)])
}
fn lists(dice: &mut Dice) -> Vec<Step> {
    let mut steps = Vec::new();
    let of = |dice: &mut Dice, count: usize| -> Vec<u32> { (0..count).map(|index| match index % 4 { 0 => u32::MAX, 1 => 0, _ => dice.word() }).collect() };
    for seed in 2..5 {
        for count in [0, 1, 2, 3, 15, 16, 17, 1023, 1024, 1025, 0xffff] {
            for shift in [0, 1, 0x1fff, 0xffff, 0x1555] {
                let list = of(dice, (count as usize).min(1025));
                steps.extend([Step::Registers(seed), pointing(POINTS, &[AT, count | shift << 16, shift ^ 0x0aaa], list)]);
            }
        }
        // The tables lie in the request's order, and in the opposite one.
        for (entry, tables, length) in [(ROTATED, 2, 14), (TABLES[0], 3, 256), (TABLES[1], 3, 256)] {
            for turned in [false, true] {
                let head: Vec<u32> = (0..tables).map(|table| AT + 4 * length * if turned { tables - 1 - table } else { table }).collect();
                steps.push(pointing(entry, &head, of(dice, (tables * length) as usize)));
            }
        }
    }
    steps
}

fn acquire() -> Step { Step::Call(ACQUIRE, vec![Argument::Session]) }
fn release() -> Step { Step::Call(RELEASE, vec![Argument::Word(6), Argument::SessionHandle]) }
fn sessions() -> Vec<Step> {
    let given = |handle: u32| call(RELEASE, &[6, handle]);
    let mut steps = vec![given(1), acquire(), given(2), given(0xffff), acquire(), release(), given(1), acquire(), release(), release()];
    for _ in 0..0x1002 { steps.extend([acquire(), release()]); }
    steps.extend([acquire(), acquire(), acquire()]);
    steps
}
fn scenarios() -> Vec<Vec<Step>> {
    let mut dice = Dice(0x0123_4567_89ab_cdef);
    let mut all = over_shapes(shapes(), Vec::new, &mut dice);
    all.push(lists(&mut dice));
    all.push(sessions());
    for ready in [0, 1, 5] { all.push(vec![Step::Device(Answers { ready: Some(ready), ..PROMPT }), Step::Registers(7), call(RESET, &[0]), Step::Registers(u32::MAX), call(RESET, &[0])]); }
    for _ in 0..12 {
        let shapes = shapes();
        all.push((0..600).map(|_| match dice.below(12) {
            0 => acquire(),
            1 => release(),
            _ => {
                let shape = &shapes[dice.below(shapes.len())];
                let request: Vec<u32> = shape.choices().iter().map(|field| dice.of(&field.taken)).collect();
                shape.step(&request)
            }
        }).collect());
    }
    all
}

/// Where the owned unit differs from stock: each case with its steps, and for its last calls the result and the effects.
fn different(guest: &mut Guest) -> Result<()> {
    expect(guest, "a reset that never ends", vec![Step::Device(NEVER), call(RESET, &[0])], &[(FAILED, stores(&[(0, 0)]))], [0, 1])?;
    let steps = UNUSED.iter().map(|entry| Step::Call(*entry, vec![Argument::Session, Argument::Block(vec![0; MORE])])).collect();
    expect(guest, "a setting nothing asks for", steps, &vec![(REFUSED, vec![]); UNUSED.len()], [UNUSED.len() as u32, 0])
}
