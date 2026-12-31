//! The cases of the sensor's supply: whole switches with their steps and waits, and what stock does not do, a request in the
//! middle of a switch and a sensor without a clock.
use super::*;

const IS_ON: u32 = 0x100_3020;
const SWITCH: u32 = 0x100_3040;
const SWITCH_IN_RESET: u32 = 0x100_312c;
const RUN_LIST: u32 = 0x74_3cb0;
const START_CLOCK: u32 = 0xef_3130;
const STOP_CLOCK: u32 = 0xef_325c;
const STATE: u32 = 0x100_317c;
/// The word that `services` gives.
const NO_CLOCK: u32 = 1;
const NO_PLACE: u32 = 2;
const ALL: usize = usize::MAX;

fn reply(cpu: &dyn Cpu, at: u32) -> Result<u32> {
    let failure = words(cpu, BLOCK, 4)?[0];
    match at {
        START_CLOCK if failure == NO_CLOCK => Ok(0x86),
        RUN_LIST if failure == NO_PLACE => Ok(0x83),
        RUN_LIST => {
            if words(cpu, LIST, 4)?[0] != 0 { return Err("two lists at once".into()); }
            put(cpu, LIST, &[get(cpu, arm::CORE[0])?])?;
            Ok(0)
        }
        _ => Ok(0),
    }
}
/// Port 5's inputs follow what is driven.
fn stored(state: &mut State, word: usize, value: u32) {
    if word == 0x140 / 4 { state.registers[0x154 / 4] = state.registers[0x154 / 4] & !(value >> 16) | value & 0xffff & value >> 16; }
}
pub(super) const UNIT: Block = Block {
    unit: &[(0x67_c648, 0x67_cd7c), (0x100_2dbc, 0x100_32cc)],
    registers: 0xfff8_9000,
    size: 0x1000,
    state: &[(STATE, 36)],
    record: None,
    calls: &[(RUN_LIST, 0), (START_CLOCK, 0), (STOP_CLOCK, 0)],
    reply,
    counts: None,
    silent: &[],
    memory: &[],
    held: &[],
    start_up: 0,
    open: 0,
    start: 0,
    without_result: &[SWITCH, SWITCH_IN_RESET],
    answers_alone: &[],
    reports_and_goes_on: &[],
    routes: &[],
    // The owned state says whether the sensor is on.
    reads_less: &[IS_ON],
    stops_halfway: &[],
    one_writer: |_| false,
    shown: |_| u32::MAX,
    stored,
    settle: |_, _| {},
    resting: &[],
    pending: |_, _| {},
    telemetry: END + 0x3000,
    tables: true,
    scenarios,
    different,
    leftovers: (|_| Ok(Vec::new()), &[]),
};

const BEGIN: u32 = CALLBACKS[0];
const END_ON: u32 = CALLBACKS[1];
const END_OFF: u32 = CALLBACKS[2];
fn on() -> Step { call(SWITCH, &[1, BEGIN, END_ON]) }
fn off() -> Step { call(SWITCH, &[0, END_OFF, 0]) }
fn scenarios() -> Vec<Vec<Step>> {
    let asked = || call(IS_ON, &[]);
    let mut steps = vec![Step::Registers(0), services(0), asked()];
    for _ in 0..3 {
        // Whole switches, a request for what is so already, and what the callers see on the way.
        steps.extend([off(), on(), Step::Nodes(1), asked(), Step::Nodes(ALL), asked(), on(), off(), Step::Nodes(ALL), asked()]);
        steps.extend([call(SWITCH, &[1, 0, END_ON]), Step::Nodes(ALL), call(SWITCH, &[0, 0, 0]), Step::Nodes(ALL)]);
        steps.extend([call(SWITCH_IN_RESET, &[1, BEGIN]), Step::Nodes(ALL), asked(), call(SWITCH_IN_RESET, &[0, END_OFF]), Step::Nodes(ALL), asked()]);
        steps.extend([call(SWITCH_IN_RESET, &[1, BEGIN]), Step::Nodes(ALL), off(), Step::Nodes(ALL)]);
    }
    vec![steps]
}

const fn bits(pin: u32, level: u32) -> u32 { 1 << (pin + 16) | level << pin }
fn waited(ms: u32) -> Effect { Effect::Waited(ms) }
fn list() -> Effect { Effect::Entered(RUN_LIST, vec![]) }
/// Stock's stores of the main supply with the clock pins, read from its code.
fn main_on() -> Vec<Effect> {
    let mut steps = stores(&[(0x3c0, bits(3, 0)), (0x140, bits(7, 1)), (0x150, 0x30_0000), (0x150, 0x3_0000), (0x140, bits(10, 1)), (0x140, bits(8, 1)), (0x150, 0x30_0010), (0x150, 0x3_0001)]);
    steps.push(Effect::Entered(START_CLOCK, vec![]));
    steps
}
fn all_off(told: Option<u32>) -> Vec<Effect> {
    let link = stores(&[(0x150, 0x30_0000), (0x150, 0x3_0000), (0x14c, 0x3_0000), (0x14c, 0x30_0000), (0x14c, 0x300_0000), (0x14c, 0x3000_0000)
        , (0x140, bits(8, 0)), (0x140, bits(10, 0)), (0x140, bits(0, 0)), (0x140, bits(2, 0)), (0x140, bits(4, 0)), (0x140, bits(6, 0))]);
    [stores(&[(0x140, bits(1, 0))]), vec![waited(1)], link, vec![Effect::Entered(STOP_CLOCK, vec![]), waited(1)], stores(&[(0x100, bits(0, 0))]), vec![waited(25)]
        , stores(&[(0x140, bits(7, 0))]), vec![waited(2)], told.map(Effect::Called).into_iter().collect()].concat()
}
fn rest_on() -> Vec<Effect> {
    [vec![waited(2)], stores(&[(0x100, bits(0, 1))]), vec![waited(6)], stores(&[(0x140, bits(1, 1))]), vec![waited(1), Effect::Called(BEGIN), waited(3), Effect::Called(END_ON)]].concat()
}
/// The unit's own counters: switched on, waited, refused, without a clock, low while on, high while off.
fn counted(guest: &Guest, name: &str, expected: [u16; 6]) -> Result<()> {
    let seen: Vec<u16> = words(&*guest.cpu, STATE, 12)?.iter().flat_map(|word| [*word as u16, (word >> 16) as u16]).collect();
    if seen == expected { Ok(()) } else { Err(format!("{name}: counts {seen:?}")) }
}
/// What the services answer from here on, given with a request for what is so already.
fn services(failure: u32) -> Step { Step::Call(SWITCH, vec![Argument::Word(0), Argument::Word(0), Argument::Word(0), Argument::Block(vec![failure])]) }
fn different(guest: &mut Guest) -> Result<()> {
    let name = "off in the middle of on";
    expect(guest, name, vec![on(), Step::Nodes(2), off(), Step::Nodes(ALL)], &[(0, vec![list()]), (0, [main_on(), rest_on()[..2].to_vec()].concat()), (0, vec![]), (0, [rest_on()[2..].to_vec(), vec![list()], all_off(Some(END_OFF))].concat())], [0, 0])?;
    counted(guest, name, [1, 1, 0, 0, 0, 0])?;
    let name = "on in the middle of off, twice";
    expect(guest, name, vec![on(), Step::Nodes(ALL), off(), Step::Nodes(1), off(), on(), Step::Nodes(ALL)],
        &[(0, vec![]), (0, vec![]), (0, [all_off(Some(END_OFF))[1..].to_vec(), vec![list()], main_on(), rest_on()].concat())], [0, 0])?;
    counted(guest, name, [2, 2, 0, 0, 0, 0])?;
    let name = "off and on again in the middle of on";
    expect(guest, name, vec![on(), Step::Nodes(1), off(), on(), Step::Nodes(ALL), call(IS_ON, &[])],
        &[(0, [rest_on(), vec![Effect::Called(BEGIN), Effect::Called(END_ON)]].concat()), (1, vec![])], [0, 0])?;
    let name = "what is asked on the way";
    let asked = || call(IS_ON, &[]);
    let seen = begun(guest, vec![on(), asked(), Step::Nodes(1), off(), asked(), on(), asked(), Step::Nodes(ALL), off(), asked(), Step::Nodes(1), asked(), on(), asked()])?;
    let answers: Vec<u32> = [1, 4, 6, 9, 11, 13].map(|at: usize| seen[at].result).into();
    if answers != [1, 0, 1, 0, 0, 1] { return Err(format!("{name}: {answers:?}")); }
    let name = "a supply pin that does not follow";
    expect(guest, name, vec![on(), Step::Nodes(ALL), Step::Registers(0), off(), Step::Nodes(ALL), Step::Registers(u32::MAX), on()], &[(0, vec![list()])], [0, 0])?;
    counted(guest, name, [1, 0, 0, 0, 1, 1])?;
    let name = "a sensor without a clock";
    expect(guest, name, vec![services(NO_CLOCK), on(), Step::Nodes(ALL), call(IS_ON, &[])],
        &[(0, vec![list()]), (0, [main_on(), vec![waited(2), waited(6), waited(1), waited(3), list()], all_off(None)].concat()), (0, vec![])], [0, 0])?;
    counted(guest, name, [0, 0, 0, 1, 0, 0])?;
    let name = "what is asked while a sensor without a clock goes off";
    let answering = |failure| Step::Call(IS_ON, vec![Argument::Block(vec![failure])]);
    let seen = begun(guest, vec![answering(NO_CLOCK), on(), asked(), Step::Nodes(5), asked(), Step::Nodes(ALL), asked()])?;
    let answers: Vec<u32> = [2, 4, 6].map(|at: usize| seen[at].result).into();
    if answers != [1, 0, 0] || seen[5].effects != all_off(None)[1..] { return Err(format!("{name}: {answers:?}, {:x?}", seen[5].effects)); }
    let name = "a sensor without a clock that finds no place to go off";
    let seen = begun(guest, vec![answering(NO_CLOCK), on(), Step::Nodes(4), answering(NO_PLACE), Step::Nodes(ALL), answering(0), on(), off(), Step::Nodes(ALL)])?;
    if seen[4].effects != [waited(3), list()] || !seen[6].effects.is_empty() || seen[8].effects != all_off(Some(END_OFF)) { return Err(format!("{name}: {seen:x?}")); }
    counted(guest, name, [0, 0, 1, 1, 0, 0])?;
    let name = "a timer without a place";
    expect(guest, name, vec![services(NO_PLACE), on(), Step::Nodes(ALL), call(IS_ON, &[])], &[(0, vec![list()]), (0, vec![]), (0, vec![])], [0, 0])?;
    counted(guest, name, [0, 0, 1, 0, 0, 0])
}
