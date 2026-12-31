//! The cases of the image input block at `0xfff10000`.
use super::*;

/// The words that show the device's progress: the two done bits of the first, and what the command channels still have.
const CONTROL: usize = 0;
const LINK_STATUS: usize = 0xa8 / 4;
const LINK_SEND: usize = 0x94 / 4;
const REMAINING: [usize; 2] = [0x160 / 4, 0x260 / 4];
const RUNS: [usize; 2] = [0x154 / 4, 0x254 / 4];
/// The planes' controls, whose bit 16 the device clears when it takes a setting.
const PLANES: [usize; 6] = [0xc4 / 4, 0xd8 / 4, 0xec / 4, 0x100 / 4, 0x114 / 4, 0x128 / 4];
fn settle(registers: &mut [u32], word: usize) { registers[word] = match word { CONTROL => registers[CONTROL] | 3, LINK_STATUS => registers[LINK_STATUS] & !1, _ => 0 }; }
fn stored(state: &mut State, word: usize, value: u32) {
    if word == CONTROL && value & 3 != 3 { state.waiting.insert(CONTROL, 0); }
    if word == LINK_SEND && value == 1 {
        state.registers[LINK_STATUS] |= 1;
        state.waiting.insert(LINK_STATUS, 0);
    }
    if let Some(link) = RUNS.iter().position(|run| *run == word) {
        state.registers[REMAINING[link]] = 0x40;
        if value == 0 { state.waiting.insert(REMAINING[link], 0); }
    }
}
fn pending(registers: &mut [u32], planes: u32) {
    for (plane, word) in PLANES.into_iter().enumerate() { registers[word] = registers[word] & !(1 << 16) | (planes >> plane & 1) << 16; }
}
pub(super) const BLOCK: Block = Block {
    unit: &[(0x65df68, 0x665224), (0xef077c, 0xef0854), (0xef0874, 0xef12f0), (0xef1b3c, 0xef2150)],
    registers: 0xfff1_0000,
    size: 0x1000,
    // The second is the handle of the last transfer and the command that the device reads.
    state: &[(0x94_31f8, 80), (0x169_c00c, 0x34)],
    record: None,
    calls: &[],
    reply: entered,
    counts: None,
    silent: &[],
    memory: &[],
    // The session, the mark that raw frames are kept back, and image 5's zeros.
    held: &[(0x82_0f20, &[6, 0x5b, 0xffff, 1]), (0x89_f6e0, &[0]), (0x169_c00c, &[0; 13])],
    start_up: START_UP,
    open: OPEN,
    start: START,
    without_result: &[START_UP, PREPARE_COMMAND, SEND_PREPARED, INTERRUPTS[0], INTERRUPTS[1], INTERRUPTS[2], PAUSE, RESUME],
    answers_alone: &[],
    reports_and_goes_on: &[SYNC_ROUTE, LINE_LENGTH_ROUTE],
    routes: &[PERIOD_ROUTES[0], PERIOD_ROUTES[1], ROUTING_ROUTE, SYNC_ROUTE, FORMAT_ROUTE, FORMAT_BIT4_ROUTE],
    reads_less: &[READ_BIT31, CONFIGURE],
    stops_halfway: &[],
    one_writer: |offset| (0xc4..0x13c).contains(&offset),
    shown: |offset| if [0x35c, 0x378].contains(&offset) { 1 } else { u32::MAX },
    stored,
    settle,
    resting: &[CONTROL, REMAINING[0], REMAINING[1]],
    pending,
    telemetry: 0x94_31f8,
    tables: false,
    scenarios,
    different,
    // The return address of the handle's allocation, which the emulator's stock leaves at a raw channel's start.
    leftovers: (leftovers, &[0x66_2f90, 0x66_2f91]),
};

const ACQUIRE: u32 = 0x65df68;
const RELEASE: u32 = 0x65e0c8;
const RESET: u32 = 0x66049c;
const START_UP: u32 = 0x662e48;
const OPEN: u32 = 0x662f10;
const CLOSE: u32 = 0x662fcc;
const START: u32 = 0x663040;
const STOP: u32 = 0x663204;
const RAW_MEMORY: u32 = 0x66382c;
const READ_RAW_MEMORY: u32 = 0x663ad0;
const OUTPUT: u32 = 0x663d38;
const REDIRECT: u32 = 0x6644c8;
const INTERRUPTS: [u32; 3] = [0x664c28, 0x664c80, 0x664cd8];
const PAUSE: u32 = 0x6651a4;
const RESUME: u32 = 0x6651c8;

/// Task 47's routes.
const PERIOD_ROUTES: [u32; 2] = [0xef09dc, 0xef0a44];
const WRITE_REGISTER: u32 = 0xef0ba0;
const READ_REGISTER: u32 = 0xef0cbc;
const SEND_LIST: u32 = 0xef0e20;
const CANCEL: u32 = 0xef0f8c;
const PREPARE_COMMAND: u32 = 0xef1014;
const SEND_PREPARED: u32 = 0xef10c0;
const FINISH: u32 = 0xef10f0;
const READ_BIT31: u32 = 0xef1b3c;
const CONFIGURE: u32 = 0xef1c44;
const ROUTING_ROUTE: u32 = 0xef1cd8;
const SYNC_ROUTE: u32 = 0xef1e68;
const FORMAT_ROUTE: u32 = 0xef1f94;
const FORMAT_BIT4_ROUTE: u32 = 0xef20b4;
const LINE_LENGTH_ROUTE: u32 = 0xef2114;


fn shapes() -> Vec<Shape> {
    use Lead::{Choice, Handle, Session};
    let session = |entry: u32, fields: Vec<Field>| Shape { entry, lead: vec![Session], fields };
    let window = |width: u32| vec![half(0, 0x3fff), half(1, width), half(0, 0x3fff), half(1, 0x4000)];
    let which = || Choice(to(1));
    let mut shapes = vec![
        session(0x65e1c4, vec![]),
        session(0x65e2c4, vec![to(1), to(1), to(1)]),
        session(0x65f0c8, vec![to(6), to(2)]),
        Shape { entry: 0x65f3d8, lead: vec![Session, which()], fields: vec![] },
        Shape { entry: 0x65f51c, lead: vec![Session, which()], fields: window(0x2000) },
        Shape { entry: 0x65f7a4, lead: vec![Session, which()], fields: vec![any(4); 2] },
        session(0x65f9c8, window(0x1000)),
        session(0x65fbf4, vec![any(4); 2]),
        Shape { entry: 0x65fcb4, lead: vec![Session, which()], fields: vec![] },
        session(0x65fd70, vec![to(1), to(1), to(2)]),
        session(0x660040, window(0x1000)),
        session(0x66026c, vec![any(4); 2]),
        session(0x66032c, vec![half(0, 0x1fff)]),
        Shape { entry: RESET, lead: vec![], fields: vec![] },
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
    for channel in 0..5 {
        shapes.push(Shape { entry: RAW_MEMORY, lead: vec![Handle(channel)], fields: vec![choice(1, 2), to(4), any(4), any(4), any(4), any(1)] });
        shapes.push(Shape { entry: READ_RAW_MEMORY, lead: vec![Handle(channel)], fields: vec![any(4); 6] });
        shapes.push(Shape { entry: OUTPUT, lead: vec![Handle(channel)], fields: vec![to(1), to(1), to(1), any(1), half(0, 0x2000), half(0, 0x1fff), half(0, 0x1fff), half(0, 0x1fff), any(2), any(4), to(4), byte(31)] });
    }
    shapes
}

/// The routes that end by themselves whatever the registers show.
fn routes() -> Vec<Shape> {
    let block = |entry: u32, fields: Vec<Field>| Shape { entry, lead: vec![], fields };
    let word = |entry: u32, field: Field| Shape { entry, lead: vec![Lead::Choice(field)], fields: vec![] };
    let period = || vec![half(1, 0x4000), half(1, 0x4000), half(1, 0x4000), half(1, 0x4000), any(4), byte(15)];
    let mut shapes: Vec<Shape> = [0xef0874, 0xef0890, 0xef08f0, 0xef0910].map(|entry| block(entry, vec![])).into();
    shapes.extend([
        block(0xef0930, vec![any(4); 3]),
        block(PERIOD_ROUTES[0], period()),
        block(PERIOD_ROUTES[1], period()),
        word(0xef0aac, to(9)),
        Shape { entry: 0xef116c, lead: vec![Lead::Choice(to(0x7f))], fields: vec![any(4)] },
        word(0xef12ac, to(0x7f)),
        Shape { entry: READ_BIT31, lead: vec![Lead::Choice(to(0x7f))], fields: vec![any(4); 6] },
        Shape { entry: CONFIGURE, lead: vec![Lead::Choice(to(0x7f)), Lead::Choice(any(4))], fields: vec![any(4); 3] },
        block(ROUTING_ROUTE, [vec![to(1); 8], vec![to(2)]].concat()),
        block(SYNC_ROUTE, vec![to(3), choice(1, 2), to(1), choice(1, 2), to(1)]),
        block(FORMAT_ROUTE, vec![to(6), to(1), to(1)]),
        word(FORMAT_BIT4_ROUTE, to(1)),
        word(LINE_LENGTH_ROUTE, half(0, 0x3000)),
    ]);
    shapes
}
/// The command link through its life, on a device that is `ready` after so many looks.
fn commands(ready: u32, dice: &mut Dice) -> Vec<Step> {
    let mut steps = vec![call(START_UP, &[]), Step::Device(Answers { ready: Some(ready), ..PROMPT }), Step::Registers(0), call(CANCEL, &[]), call(FINISH, &[])];
    let register = |dice: &mut Dice| Step::Call(WRITE_REGISTER, vec![Argument::Block(vec![dice.word(), dice.word()])]);
    let list = |address: u32, count: u32, timing: u32| call(SEND_LIST, &[address, count, timing]);
    for timing in [0, 1, 2, 3, 4, u32::MAX] { for count in [1, 2, 0x1ff, 0x200, 0x5555_0001] { steps.extend([list(0x4171_8380, count, timing), call(CANCEL, &[])]); } }
    for _ in 0..200 {
        steps.push(match dice.below(8) {
            0 | 1 => register(dice),
            2 => list(dice.word(), 1 + dice.below(0x200) as u32, dice.of(&[0, 1, 2, 3])),
            3 => call(CANCEL, &[]),
            4 => call(PREPARE_COMMAND, &[dice.word()]),
            5 => call(SEND_PREPARED, &[]),
            6 => call(FINISH, &[]),
            _ => register(dice),
        });
        // A link that is busy when it is asked, then one that rests.
        if dice.once_in(3) { steps.extend([Step::Registers(dice.word() | 2), register(dice), call(PREPARE_COMMAND, &[dice.word()]), list(dice.word(), 1, 0), Step::Registers(0)]); }
    }
    steps
}

fn open(channel: u32) -> Step { Step::Call(OPEN, vec![Argument::Word(channel), Argument::Block(vec![0x5a5a_5a5a])]) }
fn opened() -> Vec<Step> { [call(START_UP, &[])].into_iter().chain((0..5).map(open)).collect() }

fn scenarios() -> Vec<Vec<Step>> {
    let mut dice = Dice(0x1234_5678_9abc_def1);
    let mut all = over_shapes(shapes(), opened, &mut dice);
    all.extend(over_shapes(routes(), || vec![call(START_UP, &[])], &mut dice));
    for ready in [0, 1, 3, 12] { all.push(commands(ready, &mut dice)); }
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
    let begun = || vec![call(START_UP, &[])];
    expect(guest, "the closed reading of a register", [begun(), vec![call(READ_REGISTER, &[super::BLOCK])]].concat(), &[(NOT_TAKEN, vec![])], [1, 0])?;
    for count in [0, 0x201] { expect(guest, "a list the link does not take", [begun(), vec![call(SEND_LIST, &[0x4171_8380, count, 0])]].concat(), &[(NOT_TAKEN, vec![])], [1, 0])?; }
    let write = Step::Call(WRITE_REGISTER, vec![Argument::Block(vec![0x0312, 0x0145])]);
    let begins = |address: u32| stores(&[(0x140, 0), (0x170, 0x10_1000), (0x174, address), (0x178, 0), (0x15c, 7), (0x170, 0x10_1000), (0x154, 0x1_0001), (0x94, 1)]);
    let ends = || stores(&[(0x94, 0), (0x15c, 7), (0x154, 0), (0x170, 0x10_1000)]);
    let written = [stores(&[(0x98, 2), (0x9c, 2)]), vec![Effect::Cleaned(0x169_c020, vec![0x0045_1281, 0, 0, 0, 0, 0, 0, 0])], begins(0x169_c020)].concat();
    let sent = [stores(&[(0x98, 2), (0x9c, 0x1_0002)]), begins(0x0171_8380)].concat();
    // The channel's words are out at once, the link is never done.
    let stuck = Step::Device(NEVER);
    expect(guest, "a link that never ends a command", [begun(), vec![stuck.clone(), write, prompt(), call(CANCEL, &[])]].concat(), &[(NOT_TAKEN, written), (0, ends())], [0, 1])?;
    expect(guest, "a link that never ends a list", [begun(), vec![stuck, call(SEND_LIST, &[0x4171_8380, 2, 0]), prompt(), call(CANCEL, &[])]].concat(), &[(NOT_TAKEN, sent), (0, ends())], [0, 1])?;
    guest.reset()?;
    guest.run(&call(START_UP, &[]))?;
    guest.run(&call(PREPARE_COMMAND, &[0x100]))?;
    guest.seed(u32::MAX)?;
    guest.run(&Step::Device(NEVER))?;
    let finished = guest.run(&call(FINISH, &[]))?;
    if finished.result != NOT_TAKEN || telemetry(guest)?[1] != 1 || finished.effects.first() != Some(&Effect::Store(0x94, 0)) { return Err(format!("the end of a link that never rests: {finished:x?}")); }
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
