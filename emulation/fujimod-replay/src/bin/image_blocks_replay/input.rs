//! The cases of the image input block at `0xfff10000`.
use super::*;

/// The words that show the device's progress: the two done bits of the first, and what the command channels still have.
const CONTROL: usize = 0;
const REMAINING: [usize; 2] = [0x160 / 4, 0x260 / 4];
const RUNS: [usize; 2] = [0x154 / 4, 0x254 / 4];
/// The planes' controls, whose bit 16 the device clears when it takes a setting.
const PLANES: [usize; 6] = [0xc4 / 4, 0xd8 / 4, 0xec / 4, 0x100 / 4, 0x114 / 4, 0x128 / 4];
fn settle(registers: &mut [u32], word: usize) { registers[word] = if word == CONTROL { registers[CONTROL] | 3 } else { 0 }; }
fn stored(state: &mut State, word: usize, value: u32) {
    if word == CONTROL && value & 3 != 3 { state.waiting.insert(CONTROL, 0); }
    if let Some(link) = RUNS.iter().position(|run| *run == word) {
        state.registers[REMAINING[link]] = 0x40;
        if value == 0 { state.waiting.insert(REMAINING[link], 0); }
    }
}
fn pending(registers: &mut [u32], planes: u32) {
    for (plane, word) in PLANES.into_iter().enumerate() { registers[word] = registers[word] & !(1 << 16) | (planes >> plane & 1) << 16; }
}
pub(super) const BLOCK: Block = Block {
    unit: [(0x65df68, 0x665224)],
    registers: 0xfff1_0000,
    size: 0x1000,
    state: &[(0x94_31f8, 80)],
    record: None,
    // The session, and the mark that raw frames are kept back.
    held: &[(0x82_0f20, &[6, 0x5b, 0xffff, 1]), (0x89_f6e0, &[0])],
    start_up: START_UP,
    open: OPEN,
    start: START,
    without_result: &[START_UP, INTERRUPTS[0], INTERRUPTS[1], INTERRUPTS[2], PAUSE, RESUME],
    reports_and_goes_on: &[],
    stops_halfway: &[],
    shown: |offset| if [0x35c, 0x378].contains(&offset) { 1 } else { u32::MAX },
    stored,
    settle,
    resting: &[CONTROL, REMAINING[0], REMAINING[1]],
    pending,
    telemetry: 0x94_31f8,
    scenarios,
    different,
    // The return address of the handle's allocation, which the emulator's stock leaves at a raw channel's start.
    leftovers: (leftovers, &[0x66_2f90, 0x66_2f91]),
};

const ACQUIRE: u32 = 0x65df68;
const RELEASE: u32 = 0x65e0c8;
const RESET: u32 = 0x66049c;
const READ_REPLY: u32 = 0x661d70;
const START_UP: u32 = 0x662e48;
const OPEN: u32 = 0x662f10;
const CLOSE: u32 = 0x662fcc;
const START: u32 = 0x663040;
const STOP: u32 = 0x663204;
const COMMAND_MEMORY: u32 = 0x663394;
const RAW_MEMORY: u32 = 0x66382c;
const READ_RAW_MEMORY: u32 = 0x663ad0;
const OUTPUT: u32 = 0x663d38;
const REDIRECT: u32 = 0x6644c8;
const INTERRUPTS: [u32; 3] = [0x664c28, 0x664c80, 0x664cd8];
const PAUSE: u32 = 0x6651a4;
const RESUME: u32 = 0x6651c8;


fn shapes() -> Vec<Shape> {
    use Lead::{Choice, Handle, Session};
    let session = |entry: u32, fields: Vec<Field>| Shape { entry, lead: vec![Session], fields };
    let window = |width: u32| vec![half(0, 0x3fff), half(1, width), half(0, 0x3fff), half(1, 0x4000)];
    let period = || vec![half(1, 0x4000), half(1, 0x4000), half(1, 0x4000), half(1, 0x4000), to(1), byte(15)];
    let which = || Choice(to(1));
    let mut shapes = vec![
        session(0x65e1c4, vec![]),
        session(0x65e2c4, vec![to(1), to(1), to(1)]),
        session(0x65e398, [vec![to(1); 8], vec![to(2)]].concat()),
        session(0x65e7fc, vec![any(4); 9]),
        session(0x65e950, vec![to(2), to(1), to(1), to(1), to(1)]),
        session(0x65ed4c, vec![to(6), to(1), to(1)]),
        session(0x65ef74, vec![any(4); 3]),
        session(0x65f0c8, vec![to(6), to(2)]),
        Shape { entry: 0x65f3d8, lead: vec![Session, which()], fields: vec![] },
        Shape { entry: 0x65f51c, lead: vec![Session, which()], fields: window(0x2000) },
        Shape { entry: 0x65f7a4, lead: vec![Session, which()], fields: vec![any(4); 2] },
        Shape { entry: 0x65f8bc, lead: vec![Session, Choice(half(0, 0x3000))], fields: vec![] },
        session(0x65f9c8, window(0x1000)),
        session(0x65fbf4, vec![any(4); 2]),
        Shape { entry: 0x65fcb4, lead: vec![Session, which()], fields: vec![] },
        session(0x65fd70, vec![to(1), to(1), to(2)]),
        session(0x660040, window(0x1000)),
        session(0x66026c, vec![any(4); 2]),
        session(0x66032c, vec![half(0, 0x1fff)]),
        Shape { entry: 0x660440, lead: vec![], fields: vec![] },
        Shape { entry: RESET, lead: vec![], fields: vec![] },
        Shape { entry: 0x66079c, lead: vec![which()], fields: vec![any(4)] },
        Shape { entry: 0x660860, lead: vec![Session, which()], fields: vec![to(2), to(2), to(1), to(1)] },
        Shape { entry: 0x660ca0, lead: vec![which()], fields: period() },
        Shape { entry: 0x6611c4, lead: vec![which()], fields: period() },
        Shape { entry: 0x661798, lead: vec![which()], fields: vec![to(1), to(3), to(7), half(1, 0x200), half(1, 8)] },
        Shape { entry: 0x661e78, lead: vec![which()], fields: vec![any(4)] },
        Shape { entry: 0x661f3c, lead: vec![Session, Choice(to(5))], fields: vec![] },
        Shape { entry: 0x662030, lead: vec![Session, Choice(to(5)), Choice(choice(1, 3))], fields: vec![] },
        Shape { entry: 0x6621a4, lead: vec![Session, Choice(to(5))], fields: [vec![any(4), any(4), to(1), to(3), to(1), to(1), to(1)], vec![half(0, 0x3fff); 8]].concat() },
        Shape { entry: 0x662748, lead: vec![Session, Choice(to(5))], fields: vec![any(4); 11] },
        session(0x662b60, vec![to(1), to(1), to(3)]),
        Shape { entry: 0x663cdc, lead: vec![], fields: vec![] },
        Shape { entry: 0x664e14, lead: vec![], fields: vec![any(4), any(4), any(4), any(4), to(2)] },
        Shape { entry: 0x664ea8, lead: vec![], fields: vec![to(2); 5] },
        Shape { entry: 0x665088, lead: vec![], fields: vec![any(4); 5] },
    ];
    shapes.extend([0x660528, 0x6605cc, 0x6606d4, 0x661650, 0x6616f4].map(|entry| Shape { entry, lead: vec![which()], fields: vec![] }));
    for channel in 0..5 {
        shapes.push(Shape { entry: COMMAND_MEMORY, lead: vec![Handle(channel)], fields: vec![to(3), to(4), any(4), any(4), any(4), any(1)] });
        shapes.push(Shape { entry: RAW_MEMORY, lead: vec![Handle(channel)], fields: vec![choice(1, 2), to(4), any(4), any(4), any(4), any(1)] });
        shapes.push(Shape { entry: READ_RAW_MEMORY, lead: vec![Handle(channel)], fields: vec![any(4); 6] });
        shapes.push(Shape { entry: OUTPUT, lead: vec![Handle(channel)], fields: vec![to(1), to(1), to(1), any(1), half(0, 0x2000), half(0, 0x1fff), half(0, 0x1fff), half(0, 0x1fff), any(2), any(4), to(4), byte(31)] });
    }
    shapes
}

fn open(channel: u32) -> Step { Step::Call(OPEN, vec![Argument::Word(channel), Argument::Block(vec![0x5a5a_5a5a])]) }
fn opened() -> Vec<Step> { [call(START_UP, &[])].into_iter().chain((0..5).map(open)).collect() }

fn scenarios() -> Vec<Vec<Step>> {
    let mut dice = Dice(0x1234_5678_9abc_def1);
    let mut all = over_shapes(shapes(), opened, &mut dice);
    all.push(sessions());
    for ready in [0, 1, 5] { all.push(channels(ready)); }
    for _ in 0..12 { all.push(walk(&mut dice)); }
    for channel in 2..5 {
        let mut steps = opened();
        steps.extend([Step::Device(Answers { attach: false, ..PROMPT }), on_channel(START, channel, &[CALLBACKS[0]])]);
        all.push(steps);
    }
    all
}
fn sessions() -> Vec<Step> {
    let acquire = || Step::Call(ACQUIRE, vec![Argument::Session]);
    let release = || Step::Call(RELEASE, vec![Argument::Word(6), Argument::SessionHandle]);
    let mut steps = vec![call(START_UP, &[]), call(RELEASE, &[6, 1]), acquire(), call(RELEASE, &[6, 2]), call(RELEASE, &[6, 0xffff]), acquire(), release(), call(RELEASE, &[6, 1]), acquire(), release(), release()];
    for _ in 0..0x1002 { steps.extend([acquire(), release()]); }
    steps.extend([acquire(), acquire(), acquire()]);
    steps
}
/// Each channel through its life, with and without a callback, and every refusal of a handle.
fn channels(ready: u32) -> Vec<Step> {
    let mut steps = vec![Step::Device(Answers { ready: Some(ready), ..PROMPT }), call(START_UP, &[]), open(5), open(u32::MAX), Step::Call(RESET, vec![])];
    for channel in 0..5usize {
        let interrupts = || INTERRUPTS.map(|entry| call(entry, &[]));
        steps.extend([on_channel(START, channel, &[0]), on_channel(STOP, channel, &[]), on_channel(CLOSE, channel, &[]), open(channel as u32), open(channel as u32), on_channel(STOP, channel, &[])]);
        for callback in [0, CALLBACKS[channel % 3], CALLBACKS[1]] {
            for paused in [false, true] {
                steps.push(Step::Registers(channel as u32 + callback));
                if paused { steps.push(call(PAUSE, &[])); }
                steps.push(on_channel(START, channel, &[callback]));
                steps.extend(interrupts());
                steps.extend([on_channel(START, channel, &[callback]), on_channel(REDIRECT, channel, &[0x0123_4560]), call(RESUME, &[])]);
                steps.extend(interrupts());
                steps.extend([call(PAUSE, &[]), call(PAUSE, &[])]);
                steps.extend(interrupts());
                steps.extend([call(RESUME, &[]), on_channel(STOP, channel, &[]), on_channel(STOP, channel, &[])]);
                steps.extend(interrupts());
            }
        }
        steps.extend([on_channel(REDIRECT, channel, &[0x0123_4560]), on_channel(CLOSE, channel, &[]), on_channel(CLOSE, channel, &[]), on_channel(START, channel, &[0]), open(channel as u32)]);
    }
    for unknown in [0, 1, u32::MAX] { steps.extend([CLOSE, STOP].map(|entry| call(entry, &[unknown]))); steps.extend([START, REDIRECT].map(|entry| call(entry, &[unknown, CALLBACKS[0]]))); }
    steps
}
fn walk(dice: &mut Dice) -> Vec<Step> {
    let mut steps = opened();
    let shapes = shapes();
    for _ in 0..600 {
        let channel = dice.below(5);
        steps.push(match dice.below(14) {
            0 => open(channel as u32),
            1 if dice.once_in(4) => on_channel(CLOSE, channel, &[]),
            2 | 3 => on_channel(START, channel, &[dice.of(&[0, CALLBACKS[0], CALLBACKS[1], CALLBACKS[2]])]),
            4 | 5 => on_channel(STOP, channel, &[]),
            6 => call(dice.of(&INTERRUPTS), &[]),
            7 => call(dice.of(&[PAUSE, RESUME, RESUME]), &[]),
            8 => on_channel(REDIRECT, 4, &[dice.word()]),
            9 => Step::Call(ACQUIRE, vec![Argument::Session]),
            10 => Step::Call(RELEASE, vec![Argument::Word(6), Argument::SessionHandle]),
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
    let never = Step::Device(NEVER);
    let prompt = || Step::Device(PROMPT);
    let from_opened = |more: Vec<Step>| opened().into_iter().chain(more).collect::<Vec<_>>();

    expect(guest, "a reset that never ends", vec![call(START_UP, &[]), never.clone(), call(RESET, &[])], &[(FAILED, stores(&[(0, 2)]))], [0, 1])?;
    let begun = |channel: usize| vec![on_channel(START, channel, &[CALLBACKS[0]]), never.clone(), on_channel(STOP, channel, &[]), prompt(), on_channel(STOP, channel, &[])];
    expect(guest, "a command channel that never rests", from_opened(begun(0)), &[(FAILED, stores(&[(0x15c, 7), (0x154, 0), (0x170, 0)])), (-11i32 as u32, vec![])], [0, 1])?;
    let stopped = [stores(&[(0x3b4, 0x1000_0003), (0, 1), (0x3ac, 0)]), vec![Effect::Detach(0x101)]].concat();
    expect(guest, "an output channel that never rests", from_opened(begun(4)), &[(FAILED, stopped), (-11i32 as u32, vec![])], [0, 1])?;
    expect(guest, "an output channel that never rests for a new address", from_opened(vec![on_channel(START, 4, &[0]), never.clone(), on_channel(REDIRECT, 4, &[0x100])]), &[(FAILED, stores(&[(0x3b4, 0x1000_0003), (0, 1)]))], [0, 1])?;
    let restarted = |channel: usize| vec![Step::Device(Answers { attach: false, ..PROMPT }), on_channel(START, channel, &[CALLBACKS[0]]), on_channel(STOP, channel, &[]), prompt(), on_channel(START, channel, &[CALLBACKS[0]])];
    let attached = |pad: u32| Effect::Attach(pad, INTERRUPTS[pad as usize - 0x27]);
    for (channel, acknowledged, pad, run) in [(2, vec![(0x350, 7)], 0x27, vec![(0x354, 1 << 28)]), (3, vec![(0x36c, 7)], 0x28, vec![(0x370, 1 << 28)]), (4, vec![(0x3b4, 0x1000_0003)], 0x29, vec![(0x3ac, 0x8000), (0x3ac, 0xc000), (0x390, 1)])] {
        let failed = [stores(&acknowledged), vec![attached(pad)]].concat();
        let begun = [failed.clone(), stores(&run)].concat();
        expect(guest, "a channel whose interrupt was refused starts again", from_opened(restarted(channel)), &[(FAILED, failed), (-11i32 as u32, vec![]), (0, begun)], [0, 0])?;
    }
    guest.reset()?;
    guest.run(&call(START_UP, &[]))?;
    let reply = guest.run(&Step::Call(READ_REPLY, vec![Argument::Word(0), Argument::Block(vec![0x5a5a_5a5a; 3])]))?;
    if reply.result != REFUSED || reply.answer != [0, 0x5a5a_0000, 0x5a5a_5a5a] || !reply.effects.is_empty() { return Err(format!("the closed reading: {reply:x?}")); }
    Ok(())
}

/// The setting's bit below what the stack held, for the two settings.
fn leftovers(guest: &mut Guest) -> Result<Vec<u32>> {
    guest.reset()?;
    for step in opened() { guest.run(&step)?; }
    guest.state.get_mut().leftovers.clear();
    for kind in [1, 2] { guest.run(&Step::Call(RAW_MEMORY, vec![Argument::Handle(2), Argument::Block(vec![kind, 0, 0, 0, 0, 0])]))?; }
    Ok(std::mem::take(&mut guest.state.get_mut().leftovers))
}
