//! The cases of the sensor's clocks, which are requests to the clock services and three bits of a register they share.
use super::*;

const START: u32 = 0xef3130;
const CLOCK_9: u32 = 0xef320c;
const CLOCK_2: u32 = 0xef3234;
const STOP: u32 = 0xef325c;
const GATE: u32 = 0x169_c1cc;
const CONFIGURATION: u32 = 0x69_f8fc;
const AV_CLOCK: u32 = 0x64_9ab0;
const LEVEL: u32 = 0x64_99d0;
const OPEN_GATE: u32 = 0x64_9c4c;
const CLOSE_GATE: u32 = 0x64_9ddc;
/// What the services answer, in words of the block that a case gives with its call.
struct Services { divider: u32, clock: u32, opened: u32, handle: u32, closed: u32 }
impl Services {
    fn ask(self, entry: u32) -> Step { Step::Call(entry, vec![Argument::Block(vec![self.divider, self.clock, self.opened, self.handle, self.closed])]) }
}
fn reply(cpu: &dyn Cpu, at: u32) -> Result<u32> {
    let answer = |word: u32| words(cpu, BLOCK + 4 * word, 4).map(|word| word[0]);
    match at {
        CONFIGURATION => answer(0),
        AV_CLOCK => answer(1),
        OPEN_GATE => {
            if answer(2)? == 0 { put(cpu, get(cpu, arm::CORE[1])?, &[answer(3)?])?; }
            answer(2)
        }
        CLOSE_GATE => answer(4),
        _ => Ok(0),
    }
}
pub(super) const UNIT: Block = Block {
    unit: &[(0xef3130, 0xef3350)],
    registers: 0xfff8_8000,
    size: 0x1000,
    state: &[],
    record: None,
    calls: &[(CONFIGURATION, 1), (AV_CLOCK, 2), (LEVEL, 3), (OPEN_GATE, 1), (CLOSE_GATE, 1)],
    reply,
    counts: None,
    // Stock masks this core's interrupts where the owned unit takes the cross-core lock.
    silent: &[0x4_2574, 0x4_257c],
    memory: &[(GATE, 4)],
    held: &[],
    start_up: 0,
    open: 0,
    start: 0,
    without_result: &[CLOCK_9, CLOCK_2],
    answers_alone: &[],
    reports_and_goes_on: &[],
    routes: &[],
    reads_less: &[],
    stops_halfway: &[],
    // The clock services and the display change the same register.
    one_writer: |_| false,
    shown: |_| u32::MAX,
    stored: |_, _, _| {},
    settle: |_, _| {},
    resting: &[],
    pending: |_, _| {},
    // The clocks count what is not ready.
    telemetry: END + 0x3000,
    tables: true,
    scenarios,
    different,
    leftovers: (|_| Ok(Vec::new()), &[]),
};

fn scenarios() -> Vec<Vec<Step>> {
    let mut steps = Vec::new();
    let mut handle = 0x1200;
    for seed in [0, u32::MAX].into_iter().chain(1..12) {
        steps.push(Step::Registers(seed));
        for load in 0..8 { for entry in [CLOCK_9, CLOCK_2] { steps.push(call(entry, &[load])); } }
        // Not 4, which is left out.
        for divider in [0, 1, 2, 3, 5, 0xff] {
            let mut ask = |entry, opened: i32, closed: i32| { handle += 1; steps.push(Services { divider, clock: 0, opened: opened as u32, handle, closed: closed as u32 }.ask(entry)); };
            // A gate that stays open once, then one that does not open.
            for (entry, opened, closed) in [(STOP, 0, -20), (STOP, 0, 0), (STOP, 0, 0), (START, -20, 0), (START, 0, 0), (START, 0, 0), (STOP, 0, 0), (START, 0, 0)] { ask(entry, opened, closed); }
            steps.push(Services { divider, clock: -255i32 as u32, opened: 0, handle: 7, closed: 0 }.ask(STOP));
        }
    }
    vec![steps]
}
/// Where the owned unit differs from stock: without the AV clock it selects nothing and opens nothing.
fn different(guest: &mut Guest) -> Result<()> {
    let services = |clock| Services { divider: 2, clock, opened: 0, handle: 0x1200, closed: 0 };
    let begun = vec![Effect::Entered(CONFIGURATION, vec![0x18ff]), Effect::Entered(AV_CLOCK, vec![0, 1])];
    let steps = vec![services(0).ask(STOP), services(-255i32 as u32).ask(START), call(CLOCK_9, &[8]), call(CLOCK_2, &[u32::MAX])];
    expect(guest, "a sensor without its clock", steps, &[(0x86, begun), (0, vec![]), (0, vec![])], [0, 0])
}
