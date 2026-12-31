//! The cases of the statistics block at `0xfff18000`.
use super::*;

const START_UP: u32 = 0x676054;
const ACQUIRE: u32 = 0x676104;
const RELEASE: u32 = 0x676254;
const STOP_ALL: u32 = 0x676344;
const OPEN: u32 = 0x67b73c;
const CLOSE: u32 = 0x67b800;
const START: u32 = 0x67b878;
const STOP: u32 = 0x67ba44;
const INTERRUPT: u32 = 0x67bfdc;

/// What each channel still has to store, and the mark of its end.
const REMAINING: [usize; 2] = [0x890 / 4, 0x990 / 4];
const DONE: [usize; 2] = [0x8f4 / 4, 0x9f4 / 4];
const RUNS: [usize; 2] = [0x884 / 4, 0x984 / 4];
fn stored(state: &mut State, word: usize, value: u32) {
    if let Some(channel) = RUNS.iter().position(|run| *run == word) {
        state.registers[REMAINING[channel]] = 0x40;
        if value & 1 == 0 { state.waiting.insert(REMAINING[channel], 0); }
    }
    if DONE.contains(&word) { state.waiting.insert(word, 0); }
}
pub(super) const BLOCK: Block = Block {
    unit: &[(0x676054, 0x67c3e0)],
    registers: 0xfff1_8000,
    size: 0x1000,
    state: &[(0x95_6690, 28), (0x67_c3d4, 12)],
    record: Some(0x82_0f40),
    calls: &[],
    reply: entered,
    counts: None,
    silent: &[],
    memory: &[],
    held: &[(0x82_0f40, &[6, 0x5b, 0xffff, 1])],
    start_up: START_UP,
    open: OPEN,
    start: START,
    without_result: &[START_UP, INTERRUPT],
    answers_alone: &[],
    reports_and_goes_on: &[0x676c18, 0x677014, 0x6771b0, 0x6774cc],
    routes: &[],
    reads_less: &[],
    stops_halfway: &[0x6771b0, 0x678f60],
    one_writer: |_| false,
    shown: |offset| if [0, 0x880, 0x980].contains(&offset) { 1 } else { u32::MAX },
    stored,
    settle: |registers, word| registers[word] = 0,
    resting: &[REMAINING[0], REMAINING[1]],
    pending: |_, _| {},
    telemetry: 0x67_c3d4,
    tables: false,
    scenarios,
    different,
    leftovers: (leftovers, &[0, 0, 0]),
};

fn blocks() -> Field { Field { bytes: 1, taken: (1..=16).collect(), refused: vec![0, 17, 0xff] } }
fn shapes() -> Vec<Shape> {
    use Lead::{Choice, Handle, Session};
    let session = |entry: u32, fields: Vec<Field>| Shape { entry, lead: vec![Session], fields };
    let span = |last: u32| vec![half(0, last), blocks(), half(1, 0x200)];
    let segment = |last: u32| vec![half(0, last), half(1, 0x2000)];
    let grid = |last: u32| [span(0x1fff), span(last), vec![half(0, 0x1ff); 2]].concat();
    let bank = |columns: u32, rows: u32| (0..20).flat_map(|index| segment(if index < 10 { columns } else { rows })).collect::<Vec<_>>();
    let plain = || vec![half(0, 0xfff); 5];
    let switched = || [vec![any(1), half(0, 0x3f)], plain()].concat();
    let mut shapes = vec![
        session(STOP_ALL, vec![]),
        Shape { entry: 0x67647c, lead: vec![Session, Choice(to(1)), Choice(to(0x1ff))], fields: vec![] },
        session(0x6768f8, vec![any(1), any(1), any(4), any(4), to(2), any(4)]),
        session(0x676c18, grid(0x1ff9)),
        session(0x6789b4, grid(0x1ffe)),
        session(0x679490, grid(0x1ffe)),
        session(0x6771b0, bank(0x1fff, 0x1ff9)),
        session(0x678f60, bank(0x3fff, 0x1ffe)),
        session(0x677698, vec![any(1), any(4), any(4), any(1)]),
        session(0x677888, [switched(), plain(), switched(), switched()].concat()),
        session(0x678754, vec![byte(0x3f); 3]),
        session(0x679a3c, vec![to(5), half(0, 0x3ff)]),
        session(0x679c60, [segment(0x3fff), segment(0x1fff)].concat()),
        session(0x679fb0, [span(0x3fff), segment(0x1fff)].concat()),
        session(0x67a384, [segment(0x3fff), span(0x1fff)].concat()),
        session(0x67b194, [segment(0x1fff), segment(0x1ffe)].concat()),
        session(0x67aee4, vec![any(4); 3]),
        session(0x67b08c, vec![any(4), half(0, 0xff)]),
        session(0x67b634, vec![any(4), half(0, 0xff)]),
    ];
    shapes.extend([(0x677014, 4), (0x678dc4, 4), (0x6798a0, 4), (0x6774cc, 20), (0x6792b4, 20), (0x6777a4, 4), (0x6783b0, 13), (0x6788e8, 1), (0x679eac, 2), (0x67a26c, 3), (0x67a640, 3), (0x67b3ec, 2)]
        .map(|(entry, words)| session(entry, vec![any(4); words])));
    shapes.extend([0x67a80c, 0x67a930, 0x67aa54, 0x67ab78, 0x67ac9c, 0x67adc0, 0x67b510].map(|entry| Shape { entry, lead: vec![Session, Choice(any(4))], fields: vec![] }));
    shapes.push(Shape { entry: STOP, lead: vec![Handle(0)], fields: vec![] });
    shapes
}

fn open(channel: u32) -> Step { Step::Call(OPEN, vec![Argument::Word(channel), Argument::Block(vec![0x5a5a_5a5a])]) }
fn opened() -> Vec<Step> { vec![call(START_UP, &[]), open(0), open(1)] }
fn scenarios() -> Vec<Vec<Step>> {
    let mut dice = Dice(0x0fed_cba9_8765_4321);
    let mut all = over_shapes(shapes(), opened, &mut dice);
    all.push(sessions());
    for ready in [0, 1, 5] { all.push(channels(ready)); }
    for _ in 0..12 { all.push(walk(&mut dice)); }
    for channel in 0..2 {
        let mut steps = opened();
        steps.extend([Step::Device(Answers { attach: false, ..PROMPT }), on_channel(START, channel, &[CALLBACKS[0]])]);
        all.push(steps);
    }
    all
}
fn sessions() -> Vec<Step> {
    let [acquire, release] = [ACQUIRE, RELEASE].map(|entry| move || Step::Call(entry, vec![Argument::Session]));
    let given = |handle: u32| Step::Call(RELEASE, vec![Argument::Block(vec![6, handle])]);
    let mut steps = vec![call(START_UP, &[]), given(1), acquire(), given(2), given(0xffff), acquire(), release(), given(1), acquire(), release(), release()];
    for _ in 0..0x1002 { steps.extend([acquire(), release()]); }
    steps.extend([acquire(), acquire(), acquire()]);
    steps
}
/// Each channel through its life beside the other one, with and without a callback, and every refusal of a handle.
fn channels(ready: u32) -> Vec<Step> {
    let mut steps = vec![Step::Device(Answers { ready: Some(ready), ..PROMPT }), call(START_UP, &[]), open(2), open(u32::MAX)];
    for channel in 0..2usize { steps.extend([on_channel(START, channel, &[0]), on_channel(STOP, channel, &[]), on_channel(CLOSE, channel, &[]), open(channel as u32), open(channel as u32), on_channel(STOP, channel, &[])]); }
    for first in 0..2usize {
        let second = 1 - first;
        for one in [0, CALLBACKS[0]] {
            for two in [0, CALLBACKS[1]] {
                steps.extend([Step::Registers(one ^ two), on_channel(START, first, &[one]), call(INTERRUPT, &[]), on_channel(START, first, &[one]), on_channel(START, second, &[two]), call(INTERRUPT, &[])]);
                steps.extend([on_channel(STOP, first, &[]), on_channel(STOP, first, &[]), call(INTERRUPT, &[]), on_channel(START, first, &[two]), on_channel(STOP, second, &[]), call(INTERRUPT, &[]), on_channel(STOP, first, &[]), call(INTERRUPT, &[])]);
                steps.push(Step::Call(STOP_ALL, vec![Argument::Session]));
            }
        }
    }
    for channel in 0..2usize { steps.extend([on_channel(CLOSE, channel, &[]), on_channel(CLOSE, channel, &[]), on_channel(START, channel, &[0]), open(channel as u32)]); }
    for unknown in [0, 1, u32::MAX] { steps.extend([call(CLOSE, &[unknown]), call(STOP, &[unknown]), call(START, &[unknown, CALLBACKS[0]])]); }
    steps
}
fn walk(dice: &mut Dice) -> Vec<Step> {
    let mut steps = opened();
    let shapes = shapes();
    for _ in 0..600 {
        let channel = dice.below(2);
        steps.push(match dice.below(12) {
            0 => open(channel as u32),
            1 if dice.once_in(4) => on_channel(CLOSE, channel, &[]),
            2 | 3 => on_channel(START, channel, &[dice.of(&[0, CALLBACKS[0], CALLBACKS[1], CALLBACKS[2]])]),
            4 => on_channel(STOP, channel, &[]),
            5 | 6 => call(INTERRUPT, &[]),
            7 => Step::Call(ACQUIRE, vec![Argument::Session]),
            8 => Step::Call(RELEASE, vec![Argument::Session]),
            _ => {
                let shape = &shapes[dice.below(shapes.len())];
                let request: Vec<u32> = shape.choices().iter().map(|field| dice.of(&field.taken)).collect();
                shape.step(&request)
            }
        });
    }
    steps
}

/// Where the owned unit differs from stock: each case with its steps, and for its last calls the result and the effects.
fn different(guest: &mut Guest) -> Result<()> {
    let from_opened = |more: Vec<Step>| opened().into_iter().chain(more).collect::<Vec<_>>();
    let never = || Step::Device(NEVER);
    let begun = |channel: usize| vec![on_channel(START, channel, &[CALLBACKS[0]]), never(), on_channel(STOP, channel, &[]), Step::Device(PROMPT), on_channel(STOP, channel, &[])];
    for channel in 0..2 {
        let at = 0x100 * channel as u32;
        let stopped = [stores(&[(0x884 + at, 0), (0x8f8 + at, 0)]), vec![Effect::Detach(0x101)]].concat();
        expect(guest, "a channel that never rests", from_opened(begun(channel)), &[(FAILED, stopped), (-11i32 as u32, vec![])], [0, 1])?;
        let prepared = stores(&[(0x88c + at, 0), (0x8f4 + at, 1), (0x8a0 + at, 0x8000_3000 | (channel as u32) << 22), (0x8f8 + at, 0), (0x8c4 + at, 2)]);
        let failed = [prepared, vec![Effect::Attach(0x30, INTERRUPT)]].concat();
        let started = [failed.clone(), stores(&[(0x8f8 + at, 1 << 28), (0x884 + at, 1)])].concat();
        let again = vec![Step::Device(Answers { attach: false, ..PROMPT }), on_channel(START, channel, &[CALLBACKS[0]]), on_channel(STOP, channel, &[]), Step::Device(PROMPT), on_channel(START, channel, &[CALLBACKS[0]])];
        expect(guest, "a channel whose interrupt was refused starts again", from_opened(again), &[(FAILED, failed), (-11i32 as u32, vec![]), (0, started)], [0, 0])?;
        let other = vec![Step::Device(Answers { attach: false, ..PROMPT }), on_channel(START, channel, &[CALLBACKS[0]]), Step::Device(PROMPT), on_channel(START, 1 - channel, &[CALLBACKS[1]]), call(INTERRUPT, &[])];
        let told = [stores(&[(0x88c, 0), (0x8f4, 1), (0x98c, 0), (0x9f4, 1)]), vec![Effect::Called(CALLBACKS[1])]].concat();
        expect(guest, "a channel whose interrupt was refused has no caller to tell", from_opened(other), &[(0, told)], [0, 0])?;
    }
    let stopped = stores(&[(0x884, 0), (0x984, 0), (0x880, 0), (0x980, 0), (0, 0)]);
    expect(guest, "a block that never rests", from_opened(vec![never(), Step::Call(STOP_ALL, vec![Argument::Session])]), &[(FAILED, stopped)], [0, 2])?;
    let marks = [stores(&[(0x88c, 0), (0x8f4, 1), (0x98c, 0), (0x9f4, 1)]), vec![Effect::Called(CALLBACKS[0])]].concat();
    expect(guest, "an interrupt whose marks stay", from_opened(vec![on_channel(START, 0, &[CALLBACKS[0]]), never(), call(INTERRUPT, &[])]), &[(0, marks)], [0, 2])
}
fn leftovers(guest: &mut Guest) -> Result<Vec<u32>> {
    guest.reset()?;
    guest.run(&call(START_UP, &[]))?;
    guest.state.get_mut().leftovers.clear();
    guest.run(&Step::Call(STOP_ALL, vec![Argument::Session]))?;
    Ok(std::mem::take(&mut guest.state.get_mut().leftovers))
}
