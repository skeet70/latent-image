//! The cases of the block at `0xfff42000`: its settings over every field, runs with their end on the interrupt, and what the
//! kernel's services may answer.
use super::*;

const COMPLETE: u32 = 0xda_5edc;
const SUM: u32 = 0xda_5f14;
const FILTER: u32 = 0xda_5f24;
const PREPARE: u32 = 0xda_5f34;
const RELEASE: u32 = 0xda_5f4c;
const BEGIN: u32 = 0xda_5f5c;
const CONFIGURE: u32 = 0xda_5f88;
const SUBMIT: u32 = 0xda_608c;
const INITIALIZE: u32 = 0xda_6158;
const FINISH: u32 = 0xda_6184;
const TAKE: u32 = 0x72_4b68;
const GIVE_BACK: u32 = 0x72_4c00;
const LEVEL: u32 = 0x64_99d0;
const OPEN_GATE: u32 = 0x64_9c4c;
const CLOSE_GATE: u32 = 0x64_9ddc;
const WRITE_BACK: u32 = 0x4_2634;
const TELEMETRY: u32 = 0xda_6070;
/// The owned limit in milliseconds. Stock's is none.
const LIMITS: [u32; 2] = [10_000, u32::MAX];

/// What the services answer, in words of the block that a case gives with its call.
fn asked(entry: u32, taken: i32, opened: i32, handle: u32) -> Step { Step::Call(entry, vec![Argument::Block(vec![taken as u32, opened as u32, handle])]) }
fn reply(cpu: &dyn Cpu, at: u32) -> Result<u32> {
    let answer = |word: u32| words(cpu, BLOCK + 4 * word, 4).map(|word| word[0]);
    match at {
        TAKE if !LIMITS.contains(&get(cpu, arm::CORE[1])?) => Err("waits for another time".into()),
        TAKE => answer(0),
        OPEN_GATE => {
            if answer(1)? == 0 { put(cpu, get(cpu, arm::CORE[1])?, &[answer(2)?])?; }
            answer(1)
        }
        ATTACH | DETACH => {
            let [refusal, handle]: [u32; 2] = words(cpu, STACK + 4, 8)?.try_into().map_err(|_| "no answer")?;
            if at == ATTACH && refusal == 0 { put(cpu, get(cpu, arm::CORE[2])?, &[handle])?; }
            Ok(refusal)
        }
        _ => Ok(0),
    }
}
pub(super) const UNIT: Block = Block {
    unit: &[(0x68_1478, 0x68_3824), (0xda_5edc, 0xda_61d8)],
    registers: 0xfff4_2000,
    size: 0x1000,
    state: &[(TELEMETRY, 8)],
    record: None,
    calls: &[(TAKE, 1), (GIVE_BACK, 1), (LEVEL, 3), (OPEN_GATE, 1), (CLOSE_GATE, 1), (WRITE_BACK, 2), (ATTACH, 2), (DETACH, 1)],
    reply,
    counts: None,
    silent: &[],
    // Of stock's gate record the second word, whether it is open, has no reader.
    memory: &[(0x14c_e454, 68), (0x89_f740, 4)],
    held: &[],
    start_up: 0,
    open: 0,
    start: 0,
    without_result: &[COMPLETE, SUM, FILTER, PREPARE, RELEASE, BEGIN, INITIALIZE],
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
    telemetry: TELEMETRY,
    tables: true,
    scenarios,
    different,
    leftovers: (|_| Ok(Vec::new()), &[]),
};

const PLACES: [u32; 5] = [0x4b3f_de00, 0, 8, 0x5fea_0280, 0x7fff_fff8];
fn place() -> Field { Field { bytes: 4, taken: PLACES.to_vec(), refused: Vec::new() } }
fn fields(parts: &[(usize, Field)]) -> Vec<Field> { parts.iter().flat_map(|(count, field)| vec![field.clone(); *count]).collect() }
fn shape(entry: u32, parts: &[(usize, Field)]) -> Shape { Shape { entry, lead: Vec::new(), fields: fields(parts) } }
fn transfer(burst: u32, step: u32, outward: u32, bytes: u32) -> Vec<u32> { vec![3, burst, step, outward, bytes, 0x71, 0x72, 0x73, 0x74, 0x75, 0x76] }
/// With what the interrupt's service answers, behind the arguments: its refusal or 0, and the handle.
fn submit(transfers: [Vec<u32>; 2], users: [u32; 2], callback: u32, refusal: i32) -> Step {
    Step::Call(SUBMIT, vec![Argument::Block(transfers.concat()), Argument::Word(BLOCK + 44), Argument::Word(users[0]), Argument::Word(users[1]), Argument::Word(callback), Argument::Word(refusal as u32), Argument::Word(0x2200 + users[0] % 7)])
}
fn finish(refusal: i32) -> Step { call(FINISH, &[0, 0, 0, 0, 0, refusal as u32]) }
/// Live view's transfers for its 192 windows.
fn scene() -> [Vec<u32>; 2] { [transfer(16, 0, 0, 0x400_0000), transfer(1, 1, 1, 0x600)] }

fn scenarios() -> Vec<Vec<Step>> {
    let dice = &mut Dice(0x5eed);
    let burst = Field { bytes: 4, taken: vec![16, 8, 4, 2, 1, 0, 3, 17, 32], refused: Vec::new() };
    let kind = Field { bytes: 4, taken: vec![3], refused: Vec::new() };
    let shapes = vec![
        shape(SUM, &[(2, any(4)), (2, place()), (9, any(4)), (4, any(1)), (9, any(4)), (16, any(4))]),
        shape(FILTER, &[(2, any(4)), (16, place()), (1, any(4)), (4, any(1)), (6, any(4)), (17, any(4)), (16, any(4))]),
        shape(CONFIGURE, &[(1, kind), (1, burst), (2, any(4)), (1, place()), (6, any(4))]),
    ];
    let mut all = over_shapes(shapes, Vec::new, dice);
    let mut steps = Vec::new();
    for seed in [0, u32::MAX].into_iter().chain(2..12) {
        for (taken, opened) in [(0, 0), (0, -20), (-50, 0)] {
            for begun in [PREPARE, INITIALIZE] {
                steps.extend([Step::Registers(seed), asked(begun, taken, opened, 0x1200 + seed % 7), asked(INITIALIZE, taken, opened, 0x1300)]);
                for users in [[1, 2], [2, 2], [0, 7], [u32::MAX, 0x55aa_33ce]] {
                    steps.extend([call(BEGIN, &users), submit(scene(), users, CALLBACKS[seed as usize % 3], 0), call(COMPLETE, &[]), call(COMPLETE, &[]), finish(0), finish(0)]);
                    steps.extend([submit(scene(), users, 0, 0), finish(0), submit(scene(), users, CALLBACKS[0], 0), finish(0), call(COMPLETE, &[])]);
                    // An interrupt that does not attach, then one that does not go.
                    steps.extend([submit(scene(), users, CALLBACKS[1], -20), finish(0), submit(scene(), users, CALLBACKS[1], 0), finish(-20), finish(0), finish(0)]);
                }
                steps.extend([asked(RELEASE, taken, opened, 0), asked(RELEASE, taken, opened, 0)]);
            }
        }
    }
    all.push(steps);
    all
}

/// The unit's own counters: refused, kept by the other user, without a clock; then whether the settings are incomplete.
fn counted(guest: &Guest, name: &str, expected: [u16; 4]) -> Result<()> {
    let seen: Vec<u16> = words(&*guest.cpu, TELEMETRY, 8)?.into_iter().flat_map(|word| [word as u16, (word >> 16) as u16]).collect();
    if seen == expected { Ok(()) } else { Err(format!("{name}: counts {seen:?}, expected {expected:?}")) }
}
/// Where stock stops for good, the owned unit writes nothing and starts nothing until the next reset; and what it counts.
fn different(guest: &mut Guest) -> Result<()> {
    let written = vec![Effect::Entered(WRITE_BACK, vec![0, 0])];
    let started = [written.clone(), stores(&[(4, 0x201), (0, 1)])].concat();
    let mut sum = vec![0; 39];
    (sum[2], sum[3]) = (PLACES[0], PLACES[3]);
    let mut filter = vec![0; 59];
    filter[2..18].fill(PLACES[0]);
    let mut bad = Vec::new();
    for wrong in [1, 2, 4, PLACES[0] | 4, 0x8000_0000] {
        for at in [2, 3] { let mut settings = sum.clone(); settings[at] = wrong; bad.push((SUM, settings, 0)); }
        for at in 2..18 { let mut settings = filter.clone(); settings[at] = wrong; bad.push((FILTER, settings, 0)); }
        bad.push((CONFIGURE, transfer(1, 1, 1, wrong), 1));
    }
    for kind in [0, 1, 2, 4, u32::MAX] { let mut other = transfer(1, 1, 1, 8); other[0] = kind; bad.push((CONFIGURE, other, 1)); }
    for (entry, settings, result) in bad {
        let name = format!("{entry:#x} {settings:x?}");
        let seen = begun(guest, vec![Step::Call(entry, vec![Argument::Block(settings)]), call(BEGIN, &[1, 2])])?;
        if (seen[0].result, &seen[0].effects) != (result, &Vec::new()) || seen[1].effects != written { return Err(format!("{name}: {seen:x?}")); }
        counted(guest, &name, [1, 0, 0, 1])?;
        guest.run(&finish(0))?;
        if guest.run(&call(BEGIN, &[1, 2]))?.effects != started { return Err(format!("{name}: does not start after the reset")); }
        counted(guest, &name, [1, 0, 0, 0])?;
    }
    for refused in 0..2 {
        let mut transfers = scene();
        transfers[refused][0] = 2;
        let seen = begun(guest, vec![submit(transfers, [1, 2], CALLBACKS[0], 0)])?;
        let stored = seen[0].effects.iter().filter(|effect| matches!(effect, Effect::Store(..))).count();
        if seen[0].result != 1 || stored != 11 * refused || seen[0].effects.contains(&written[0]) { return Err(format!("a refused transfer {refused}: {seen:x?}")); }
    }
    begun(guest, vec![asked(PREPARE, -50, 0, 7), asked(PREPARE, 0, -20, 7)])?;
    counted(guest, "services", [0, 1, 1, 0])
}
