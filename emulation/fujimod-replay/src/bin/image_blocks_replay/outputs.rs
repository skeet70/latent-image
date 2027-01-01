//! The cases of the output channels at `0xfff12000` and `0xfff13000`.
use super::*;

const ACQUIRE: u32 = 0x671aa8;
const RELEASE: u32 = 0x671bf8;
const RESET_ALL: u32 = 0x671cc0;
const RESET: u32 = 0x673f1c;
const OPEN: u32 = 0x673af8;
const CLOSE: u32 = 0x673b90;
const START: u32 = 0x673c28;
const STOP: u32 = 0x673db8;
const INTERRUPTS: [u32; 2] = [0x674254, 0x674290];

const CONTROLS: [usize; 2] = [0, 0x1000 / 4];
fn stored(state: &mut State, word: usize, value: u32) { if CONTROLS.contains(&word) && value & 1 == 0 { state.waiting.insert(word, 0); } }
pub(super) const UNIT: Block = Block {
    unit: &[(0x671aa8, 0x6742cc)],
    registers: 0xfff1_2000,
    size: 0x2000,
    state: &[(0x67_2c78, 12)],
    record: Some(0x82_0f30),
    calls: &[],
    reply: entered,
    counts: None,
    silent: &[],
    memory: &[],
    // The session, and stock's two channels, which are the owned unit's too.
    held: &[(0x82_0f30, &[6, 0x5b, 0xffff, 1]), (0x95_ca48, &[0; 8])],
    // The block has no start-up.
    start_up: 0,
    open: OPEN,
    start: START,
    without_result: &INTERRUPTS,
    answers_alone: &[],
    reports_and_goes_on: &[],
    routes: &[],
    reads_less: &[],
    stops_halfway: &[],
    one_writer: |_| false,
    shown: |_| u32::MAX,
    stored,
    settle: |registers, word| registers[word] |= 1,
    resting: &CONTROLS,
    pending: |_, _| {},
    telemetry: 0x67_2c78,
    tables: false,
    scenarios,
    different,
    leftovers: (|_| Ok(Vec::new()), &[]),
};

/// Requests whose words come before the channel's number.
fn requests() -> Vec<(u32, Vec<Field>)> {
    let eighths = |values: &[u32]| Field { bytes: 2, taken: values.to_vec(), refused: vec![4, 9, 0x7ff, 0x801, 0x808, 0x1000, 0xfff8] };
    let coordinate = |bytes: usize| Field { bytes, ..half(0, 0x1fff) };
    let readback = vec![to(1), half(0, 0xff), to(3), to(4)];
    let address = vec![
        Field { bytes: 4, taken: vec![0, 0x10, 0x1234_5670, 0x3fff_fff0], refused: vec![1, 8, 0x3fff_ffff, 0x4000_0000, 0x8000_0000, u32::MAX] },
        Field { bytes: 2, taken: vec![0, 8, 0x1550, 0x1ff8], refused: vec![1, 4, 0x1ffc, 0x2000, 0xfff8] },
    ];
    let mut requests = vec![
        (0x671eec, vec![half(1, 0x1000); 2]),
        (0x6720d8, vec![to(1), half(0, 0xffff), half(0, 0xffff)]),
        (0x6722ec, vec![coordinate(2), coordinate(2)]),
        (0x6724a8, vec![coordinate(4), coordinate(4)]),
        (0x67266c, vec![coordinate(4), coordinate(4)]),
        (0x672830, vec![half(0, 0x7fff), half(0, 0x7fff), byte(8), byte(32)]),
        (0x672b2c, vec![any(4); 31]),
        (0x672c84, vec![eighths(&[8, 16, 0x550, 0x7f8, 0x800]), half(1, 0x800), eighths(&[0, 8, 0x550, 0x7f8]), eighths(&[8, 16, 0x550, 0x7f8, 0x800])]),
        (0x6730b4, readback),
        (0x6734d4, address),
        (0x67395c, vec![byte(15), byte(15)]),
    ];
    requests.extend([(0x672044, 1), (0x6721e8, 2), (0x6725e0, 2), (0x672a50, 2), (0x672fcc, 2), (0x6732f0, 4), (0x6736b4, 2), (0x673a6c, 1)].map(|(entry, words)| (entry, vec![any(4); words])));
    requests
}
fn asks(dice: &mut Dice) -> Vec<Vec<Step>> {
    let mut all = Vec::new();
    for (entry, fields) in requests() {
        let count = fields.len();
        for made_up in [false, true] {
            let mut steps = Vec::new();
            for index in 0..SAMPLES {
                // One field at a time takes a value stock may refuse.
                let odd = dice.below(2 * count);
                let request: Vec<_> = fields.iter().enumerate().map(|(place, field)| (field.bytes, if place == odd && !field.refused.is_empty() { dice.of(&field.refused) } else { dice.of(&field.taken) })).collect();
                steps.push(Step::Registers(match (made_up, index % 2) { (false, 0) => 0, (false, _) => u32::MAX, (true, _) => index as u32 + 2 }));
                steps.push(asked(entry, &request, dice.below(2) as u32));
            }
            all.push(steps);
        }
    }
    all
}
fn asked(entry: u32, request: &[(usize, u32)], channel: u32) -> Step { Step::Call(entry, vec![Argument::Session, Argument::Block(packed(request)), Argument::Word(channel)]) }

fn acquire() -> Step { Step::Call(ACQUIRE, vec![Argument::Session]) }
fn release() -> Step { Step::Call(RELEASE, vec![Argument::Word(6), Argument::SessionHandle]) }
fn sessions() -> Vec<Step> {
    let given = |handle: u32| call(RELEASE, &[6, handle]);
    let mut steps = vec![given(1), acquire(), given(2), given(0xffff), acquire(), release(), given(1), acquire(), release(), release()];
    for _ in 0..0x1002 { steps.extend([acquire(), release()]); }
    steps.extend([acquire(), acquire(), acquire()]);
    steps
}

fn open(channel: usize) -> Step { Step::Call(OPEN, vec![Argument::Block(vec![0x5a5a_5a5a]), Argument::Word(channel as u32)]) }
fn of(entry: u32, channel: usize) -> Step { on_channel(entry, channel, &[channel as u32]) }
fn start(channel: usize, callback: u32) -> Step { on_channel(START, channel, &[callback, channel as u32]) }
fn controls(ready: u32) -> Vec<Step> {
    let mut steps = vec![Step::Device(Answers { ready: Some(ready), ..PROMPT })];
    for registers in [0, u32::MAX, 5, 6] {
        for channel in 0..2 { for on in [0, 1, 2, u32::MAX] { steps.extend([Step::Registers(registers), call(0x671e50, &[0, on, channel])]); } }
        for channel in 0..2 { steps.extend([Step::Registers(registers), call(RESET, &[0, channel])]); }
        steps.extend([Step::Registers(registers), call(RESET_ALL, &[0])]);
    }
    steps
}
/// Each channel through its life beside the other one, with and without a callback, and every refusal of a handle.
fn channels() -> Vec<Step> {
    let mut steps = Vec::new();
    for channel in 0..2 { steps.extend([open(channel), open(channel), of(STOP, channel), start(channel, 0), of(STOP, channel), of(CLOSE, channel), open(channel)]); }
    // A handle of the other channel.
    for channel in 0..2 { for entry in [CLOSE, STOP] { steps.push(on_channel(entry, channel, &[1 - channel as u32])); } steps.push(on_channel(START, channel, &[0, 1 - channel as u32])); }
    for first in 0..2 {
        let second = 1 - first;
        for one in [0, CALLBACKS[0]] {
            for two in [0, CALLBACKS[1]] {
                let told = || INTERRUPTS.map(|entry| call(entry, &[]));
                steps.extend([start(first, one), start(first, one)]);
                steps.extend(told());
                steps.push(start(second, two));
                steps.extend(told());
                steps.extend([of(STOP, first), of(STOP, first)]);
                steps.extend(told());
                steps.extend([start(first, two), of(STOP, second), of(STOP, first)]);
                steps.extend(told());
            }
        }
    }
    for channel in 0..2 { steps.extend([of(CLOSE, channel), of(CLOSE, channel), start(channel, 0), of(STOP, channel), open(channel)]); }
    for channel in 0..2 { for unknown in [0, 1, u32::MAX] { steps.extend([call(CLOSE, &[unknown, channel]), call(STOP, &[unknown, channel]), call(START, &[unknown, CALLBACKS[0], channel])]); } }
    steps
}
fn walk(dice: &mut Dice) -> Vec<Step> {
    let requests = requests();
    let mut steps = vec![open(0), open(1)];
    for _ in 0..600 {
        let channel = dice.below(2);
        steps.push(match dice.below(14) {
            0 => open(channel),
            1 if dice.once_in(4) => of(CLOSE, channel),
            2 | 3 => start(channel, dice.of(&[0, CALLBACKS[0], CALLBACKS[1], CALLBACKS[2]])),
            4 => of(STOP, channel),
            5 | 6 => call(INTERRUPTS[channel], &[]),
            7 => acquire(),
            8 => release(),
            9 => call(RESET, &[0, channel as u32]),
            10 => call(RESET_ALL, &[0]),
            _ => {
                let (entry, fields) = &requests[dice.below(requests.len())];
                asked(*entry, &fields.iter().map(|field| (field.bytes, dice.of(&field.taken))).collect::<Vec<_>>(), channel as u32)
            }
        });
    }
    steps
}
fn scenarios() -> Vec<Vec<Step>> {
    let mut dice = Dice(0x0246_8ace_1357_9bdf);
    let mut all = asks(&mut dice);
    all.push(sessions());
    for ready in [0, 1, 5] { all.push(controls(ready)); }
    all.push(channels());
    for _ in 0..12 { all.push(walk(&mut dice)); }
    for channel in 0..2 { all.push(vec![open(channel), Step::Device(Answers { attach: false, ..PROMPT }), start(channel, CALLBACKS[0])]); }
    all
}

/// Where the owned unit differs from stock: each case with its steps, and for its last calls the result and the effects.
fn different(guest: &mut Guest) -> Result<()> {
    let refuse = || Step::Device(Answers { attach: false, ..PROMPT });
    for channel in 0..2 {
        let at = 0x1000 * channel as u32;
        let (pad, handler) = (0x2e + channel as u32, INTERRUPTS[channel]);
        let begun = vec![Effect::Store(0xd8 + at, 1), Effect::Attach(pad, handler)];
        let steps = vec![open(channel), refuse(), start(channel, CALLBACKS[0]), call(handler, &[]), of(STOP, channel), Step::Device(PROMPT), start(channel, CALLBACKS[1])];
        expect(guest, "a channel whose interrupt was refused starts again and has no caller to tell", steps, &[(FAILED, begun.clone()), (0, stores(&[(0xd4 + at, 1)])), (-11i32 as u32, vec![]), (0, begun)], [0, 0])?;
        expect(guest, "a reset that never ends", vec![Step::Device(NEVER), call(RESET, &[0, channel as u32])], &[(FAILED, stores(&[(at, 0)]))], [0, 1])?;
    }
    expect(guest, "two resets that never end", vec![Step::Device(NEVER), call(RESET_ALL, &[0])], &[(FAILED, stores(&[(0, 0), (0xd4, 0x3_3ff1), (0x1000, 0), (0x10d4, 0x3_3ff1)]))], [0, 2])?;
    let unknown = |entry: u32, before: &[u32]| call(entry, &[before, &[2]].concat());
    let mut steps: Vec<Step> = requests().into_iter().map(|(entry, _)| Step::Call(entry, vec![Argument::Session, Argument::Block(vec![0; 31]), Argument::Word(2)])).collect();
    steps.extend([unknown(RESET, &[0]), unknown(0x671e50, &[0, 1]), unknown(CLOSE, &[1]), unknown(STOP, &[1]), unknown(START, &[1, 0]), open(2)]);
    let refused = vec![(REFUSED, vec![]); steps.len()];
    expect(guest, "a channel that does not exist", steps, &refused, [refused.len() as u32, 0])
}
