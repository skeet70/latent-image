//! `charger-compare MEMORY`: the linked charger against stock's start and stop in Unicorn, its own rows, and single-word faults
//! in its code. MEMORY is a copy of the camera's memory from address 0.

use std::collections::BTreeMap;
use std::process::ExitCode;

use stock_compare::{DeviceWrite, Stock};
use xm1_flash::charge::State;
use xm1_flash::charger::{registers, SECOND_LIMIT};
use xm1_flash::limit::Allowance;
use xm1_trace_wire::charger_progress as wire;

const LINKED: &[u8] = include_bytes!(env!("LINKED"));
const WORDS: u32 = wire::ALIAS + wire::BASE;
const CODE: u32 = 0x00b2_7180;

/// The entries of `flash-charger.ld`, in their order.
#[derive(Clone, Copy)]
enum Entry {
    Tick,
    Run,
    Start,
    SetLeave,
    Tail,
}

impl Entry {
    const fn address(self) -> u32 {
        CODE + 4 * self as u32
    }
}

/// `xm1_charger_run`'s words.
#[derive(Clone, Copy)]
enum Task {
    Request,
    Hold,
    Poll,
    Fired,
    End,
}

const LENS_1: u32 = 3;

const STOCK_START: u32 = 0x006b_5b40;
const STOCK_STOP: u32 = 0x006b_4e54;
const STOCK_FULL: u32 = 0x006b_53a0;
const DESCRIPTOR: u32 = 0x007c_bc28;
/// Set to 0 by stock's full check.
const STOCK_POLLS: u32 = 0x4089_ea68;
const STOCK_ON: u32 = 0x008e_1f30;

const PROGRAM: u32 = 0x0065_0738;
const WAIT: u32 = 0x0072_3ce8;
const LOCK: u32 = 0x0072_35d8;
const UNLOCK: u32 = 0x0072_36b0;
const LOG: u32 = 0x0072_6658;
const ERROR_LOG: u32 = 0x0072_6c74;
/// The pulse timers' states, then their handles, twelve words each and twelve apart.
const CHANNEL_STATE: u32 = 0x0095_5a00 + 4 * 3;
const CHANNEL_HANDLE: u32 = 0x0095_5a60 + 4 * 3;

const READ_ITEM: u32 = 0x0069_f8fc;
const ITEMS: u32 = 0x7001_0000;
/// Body B's pulse frequency in kHz and its wait in ticks.
const CONFIGURATION: [(u32, u8); 2] = [(0x121a, FREQUENCY as u8), (0x121b, WAIT_TICKS as u8)];

const PORTS: u32 = 0xfff8_9000;
const TIMERS: u32 = 0xfffa_9000;
/// Takes the wait's argument, so that it stands in the order of the stores.
const WAITED: u32 = TIMERS + 0xff0;

/// The wait's answer, and a word that is stored during it with its value.
const IN_WAIT: u32 = FRAME + 0x90;
const NOWHERE: u32 = FRAME + 0xa0;

const NOW: u32 = 5000;
const LIMIT: u32 = 700;
const WAIT_TICKS: u32 = 30;
const FREQUENCY: u32 = 10;
const BX_LR: u32 = 0xe12f_ff1e;
/// The calls to stock's services are relative, and core 1 makes none.
const CORE1_CODE: u32 = 0x00b3_6000;
const NOP: u32 = 0xe320_f000;

/// Interrupts on.
const SUPERVISOR: u32 = 0x13;
const SAVED: [u32; 8] = [0x5a5a_5a44, 0x5a5a_5a55, 0x5a5a_5a66, 0x5a5a_5a77, 0x5a5a_5a88, 0x5a5a_5a99, 0x5a5a_5aaa, 0x5a5a_5abb];

const FRAME: u32 = 0x7000_0000;
/// In branch range of the code.
const PROBE: u32 = 0x00b3_5c00;
const STACK_TOP: u32 = 0x701f_0000;
const STACK_BYTES: u32 = 0x400;
const UNTOUCHED: u32 = 0x5b5b_5b5b;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Service {
    Sound,
    ProgramFails,
}

struct Machine {
    stock: Stock,
    /// Whether a store to the pin came with interrupts on. Stock's does.
    unmasked: std::cell::Cell<bool>,
    /// What every word below the stack's top holds before a call.
    stack: std::cell::Cell<u32>,
}

type Rows = BTreeMap<String, Result<Vec<u32>, String>>;

impl Machine {
    fn new(memory: &[u8], code: &[u32], service: Service) -> Self {
        let mut stock = Stock::new(memory);
        stock.limit_instructions(100_000);
        stock.add_devices(PORTS);
        stock.add_devices(TIMERS);
        for function in [LOCK, UNLOCK, LOG, ERROR_LOG] {
            stock.answer(function, 0);
        }
        // ldr r1, [pc, #4]; ldrb r0, [r1, r0]; bx lr
        stock.write_words(READ_ITEM, &[0xe59f_1004, 0xe7d1_0000, BX_LR, ITEMS]);
        for (item, value) in CONFIGURATION {
            stock.write(ITEMS + item, &[value]);
        }
        if service == Service::ProgramFails {
            stock.answer(PROGRAM, -30i32 as u32);
        }
        // ldr r1, [pc, #20]; str r0, [r1]; ldr r1, [pc, #16]; ldm r1, {r0, r1, r2}; str r2, [r1]; bx lr
        stock.write_words(WAIT, &[0xe59f_1014, 0xe581_0000, 0xe59f_1010, 0xe891_0007, 0xe581_2000, BX_LR, 0, WAITED, IN_WAIT]);
        // Step::MayStart, for a give-back that reads its step from address 8, its number.
        stock.write_words(8, &[7]);
        stock.write_words(CODE, code);
        stock.write_words(Entry::Tail.address(), &[BX_LR]);
        // push {r4-r11, lr}; ldr lr, [pc, #20]; ldm lr, {r0-r12}; bl tick; ldr lr, [pc, #12]; add lr, lr, #64; stm lr, {r0-r12};
        // pop {r4-r11, pc}; .word FRAME
        let to_tick = 0xeb00_0000 | (Entry::Tick.address().wrapping_sub(PROBE + 12 + 8) >> 2 & 0x00ff_ffff);
        stock.write_words(PROBE, &[0xe92d_4ff0, 0xe59f_e014, 0xe89e_1fff, to_tick, 0xe59f_e008, 0xe28e_e040, 0xe88e_1fff, 0xe8bd_8ff0, FRAME]);
        Self { stock, unmasked: false.into(), stack: UNTOUCHED.into() }
    }

    fn reset(&self) {
        self.stock.take_writes();
        self.stock.take_masks();
        self.unmasked.set(false);
        self.stock.write_words(CHANNEL_STATE, &[0]);
        self.stock.write_words(CHANNEL_HANDLE, &[0]);
        self.stock.write_words(STOCK_ON, &[0]);
        self.stock.write_words(IN_WAIT, &[0, NOWHERE, 0]);
        self.stock.write_words(WORDS, &[0; wire::BYTES as usize / 4]);
        self.stock.write_words(SECOND_LIMIT, &[0]);
        self.stock.write_words(registers::TICK, &[NOW]);
        self.stock.set_register(registers::PORT_3_LEVEL, u32::MAX);
        self.stock.set_register(registers::PORT_7_LEVEL, u32::MAX);
    }

    fn call(&self, entry: Entry, arguments: &[u32]) -> Result<(), String> {
        self.at(entry.address(), arguments)
    }

    /// Every call starts with interrupts on and has to end so.
    fn at(&self, address: u32, arguments: &[u32]) -> Result<(), String> {
        self.stock.set_mode(SUPERVISOR);
        self.stock.set_saved_registers(SAVED);
        self.stock.write_words(STACK_TOP - STACK_BYTES, &[self.stack.get(); STACK_BYTES as usize / 4]);
        self.stock.call(address, arguments).map_err(|fault| fault.0)?;
        if self.stock.mode() == SUPERVISOR && self.stock.saved_registers() == SAVED { Ok(()) } else { Err("the call changed the mode, the mask or a saved register".into()) }
    }

    fn run(&self, task: Task) -> Result<(), String> {
        self.call(Entry::Run, &[task as u32, LIMIT])
    }

    fn leaves(&self) -> Result<(), String> {
        (0..8).try_for_each(|sender| self.call(Entry::SetLeave, &[sender, 1]))
    }

    fn start(&self, percent: u32) -> Result<(), String> {
        self.started(percent, FREQUENCY)
    }

    fn started(&self, percent: u32, frequency: u32) -> Result<(), String> {
        self.reset();
        self.leaves()?;
        self.run(Task::Request)?;
        self.call(Entry::Start, &[percent, frequency, WAIT_TICKS, 0])
    }

    fn tick(&self, now: u32) -> Result<(), String> {
        self.stock.write_words(registers::TICK, &[now]);
        let before: Vec<u32> = (0..13).map(|register| 0x5a00_0000 + register).collect();
        self.stock.write_words(FRAME, &before);
        self.at(PROBE, &[])?;
        if self.stock.words(FRAME + 0x40, 13) == before { Ok(()) } else { Err("the tick changed a register".into()) }
    }

    fn stores(&self) -> Vec<u32> {
        let mut stores: Vec<DeviceWrite> = self.stock.take_writes();
        let masks = self.stock.take_masks();
        let pin = stores.iter().zip(&masks).filter(|(store, _)| store.address == registers::PORT_7_OUTPUT);
        self.unmasked.set(self.unmasked.get() | pin.clone().any(|(_, &mask)| mask != 0xc0));
        stores.dedup();
        stores.iter().flat_map(|store| [store.address, store.value]).collect()
    }

    /// The device stores, then the driver's words, the second limit and the channel's state.
    fn outcome(&self) -> Vec<u32> {
        let mut outcome = self.stores();
        outcome.push(self.unmasked.get().into());
        outcome.extend(self.stock.words(WORDS, 6));
        outcome.push(u32::from(self.stock.words(WORDS + wire::SLOT, 1)[0] != 0));
        outcome.extend(self.stock.words(SECOND_LIMIT, 1));
        outcome.extend(self.stock.words(CHANNEL_STATE, 1));
        outcome
    }

    fn stock_charge(&self, percent: u32) -> Result<Vec<u32>, String> {
        self.reset();
        self.stock.call(STOCK_START, &[DESCRIPTOR, percent]).map_err(|fault| fault.0)?;
        self.stock.call(STOCK_STOP, &[DESCRIPTOR]).map_err(|fault| fault.0)?;
        Ok(self.stores())
    }

    fn charge(&self, percent: u32) -> Result<Vec<u32>, String> {
        self.start(percent)?;
        self.run(Task::End)?;
        let stores = self.stores();
        if self.unmasked.get() { Err("the pin is stored with interrupts on".into()) } else { Ok(stores) }
    }
}

/// The state with the time left. The start of the last time with the pin high stays in the third word.
type Words = [u32; 3];

const CHARGING: Words = [State::Charging as u32, LIMIT, NOW];

/// `slot` is whether the task still has to give the pulse timer back.
fn low(leaves: [u32; 2], [state, budget, since]: Words, slot: bool) -> Vec<u32> {
    vec![0, leaves[0], leaves[1], 0, state, budget, since, slot.into(), 0, if slot { 3 } else { 0 }]
}

const ALL: [u32; 2] = [0xa5a5_a5a5; 2];
const LENS_1_GONE: [u32; 2] = [0x00a5_a5a5, 0xa5a5_a5a5];
const PIN_LOW: [u32; 2] = [registers::PORT_7_OUTPUT, 0x10_0000];
const PULSE_OFF: [u32; 2] = [registers::PULSE_TIMERS, 0x8_0000];

fn off(leaves: [u32; 2], state: Words, slot: bool) -> Vec<u32> {
    [&PIN_LOW[..], &PULSE_OFF, &low(leaves, state, slot)].concat()
}

const FIRST: u32 = 1 << 31 | (NOW + LIMIT);

/// With both limits standing.
fn limited(mut row: Vec<u32>, first: u32) -> Vec<u32> {
    let words = row.len() - 10;
    (row[words + 3], row[words + 8]) = (first, FIRST + 5);
    row
}

/// A start whose limit word answers `value` whatever is stored: the pin stays low, and the state after it.
fn limit_reads(memory: &[u8], code: &[u32], word: u32, value: u32) -> Result<Vec<u32>, String> {
    let mut machine = Machine::new(memory, code, Service::Sound);
    machine.reset();
    machine.stock.replace_by_devices(WORDS & !0xfff);
    for (offset, value) in [(wire::LEAVES, ALL[0]), (wire::LEAVES + 4, ALL[1]), (wire::STATE, State::Waiting as u32), (wire::BUDGET, LIMIT)] {
        machine.stock.set_register(WORDS + offset, value);
    }
    machine.stock.fix_register(word, value);
    machine.call(Entry::Start, &[10, FREQUENCY, WAIT_TICKS, 0])?;
    let writes = machine.stock.take_writes();
    let mut outcome: Vec<u32> = writes.iter().filter(|store| store.address == registers::PORT_7_OUTPUT).map(|store| store.value).collect();
    outcome.push(machine.stock.register(WORDS + wire::STATE));
    Ok(outcome)
}

/// What each row has to give, beside the stock comparison.
fn wanted() -> Rows {
    let after = |state: State, left| [state as u32, left, NOW];
    let before = |state: State| [state as u32, LIMIT, 0];
    let [state, budget, since] = CHARGING;
    let held = vec![0, ALL[0], ALL[1], FIRST, state, budget, since, 1, FIRST + 5, 3];
    let timed_out = |slot| off(ALL, after(State::TimeUsedUp, LIMIT), slot);
    let rows = [
        ("charging: a tick before the limit", held.clone()),
        ("charging: the last tick before the limit", held.clone()),
        ("charging: a poll before full", held.clone()),
        ("charging: full, the third tick", held.clone()),
        ("charging: full, the fourth tick", off(ALL, after(State::Ready, 0), true)),
        ("charging: full at the limit's tick", off(ALL, after(State::Ready, 0), true)),
        ("charging: another start", held.clone()),
        ("charging: another request", held.clone()),
        ("charging: words outside the entries' types", held.clone()),
        ("charging: core 1", held),
        ("charging: a damaged time left", off(ALL, [State::Damaged as u32, Allowance::MOST.0 + 1, NOW], true)),
        ("charging: a damaged state, then the task", off(ALL, after(State::Damaged, LIMIT), false)),
        ("requests outside the type", low(ALL, [0; 3], false)),
        ("charging: the limit's tick", limited(timed_out(true), FIRST)),
        ("charging: a tick past the limit", limited(timed_out(true), FIRST)),
        ("charging: a damaged first limit", limited(timed_out(true), NOW + 9000)),
        ("charging: a damaged state", off(ALL, after(State::Damaged, LIMIT), true)),
        ("charging: the tick after a withdrawn leave", off(LENS_1_GONE, after(State::Waiting, LIMIT - 11), true)),
        ("charging: the tick after the flash closed", off(ALL, after(State::Waiting, LIMIT - 11), true)),
        ("charging: the task after a withdrawn leave", off(LENS_1_GONE, after(State::Waiting, LIMIT - 1), false)),
        ("charging: full", off(ALL, after(State::Ready, 0), false)),
        ("charging: end", off(ALL, after(State::Idle, LIMIT - 1), false)),
        ("limit's tick, then the task", limited(low(ALL, after(State::TimeUsedUp, LIMIT), false), FIRST)),
        ("limit's tick, then a new request", limited(low(ALL, after(State::TimeUsedUp, LIMIT), false), FIRST)),
        ("fired", low(ALL, after(State::Idle, 0), false)),
        ("idle: a tick", low(ALL, [0; 3], false)),
        ("cleared words", low([0; 2], before(State::Waiting), false)),
        ("level 0", low(ALL, before(State::Waiting), false)),
        ("level 100", low(ALL, before(State::Waiting), false)),
        ("the flash is closed", low(ALL, before(State::Waiting), false)),
        ("the second limit is taken", {
            let mut row = off(ALL, before(State::LimitRefused), false);
            row.splice(..0, [WAITED, WAIT_TICKS]);
            row
        }),
        ("the pulse timer is taken", off(ALL, before(State::PulseRefused), false)),
    ];
    let waited = |row: Vec<u32>| [vec![WAITED, WAIT_TICKS], row].concat();
    let rows = rows.into_iter().chain([
        ("a leave goes during the wait", waited(off(LENS_1_GONE, before(State::Waiting), false))),
        ("the flash closes during the wait", waited([&[registers::PORT_3_LEVEL, !registers::FLASH_OPEN], &off(ALL, before(State::Waiting), false)[..]].concat())),
        ("tasks outside the type while a charge waits", low(ALL, before(State::Waiting), false)),
        ("the first limit reads otherwise", vec![0x10_0000, State::LimitRefused as u32]),
        ("the second limit reads otherwise", vec![0x10_0000, State::LimitRefused as u32]),
        ("settings outside the type", low(ALL, before(State::Waiting), false)),
        ("the state changes during the wait", waited([&PULSE_OFF[..], &low(ALL, before(State::Idle), false)].concat())),
    ]);
    let mut rows: Rows = rows.map(|(name, row)| (name.to_owned(), Ok(row))).collect();
    let refused = |waited: &[u32]| Ok([waited, &off(ALL, before(State::PulseRefused), false)].concat());
    rows.insert("the pulse timer is not programmed".into(), refused(&[]));
    rows.insert("the wait fails".into(), refused(&[WAITED, WAIT_TICKS]));
    rows
}

/// The stores from the channel's programming on, without its registers.
fn without_programming(outcome: Vec<u32>) -> Vec<u32> {
    let split = outcome.len() - 10;
    let (stores, rest) = outcome.split_at(split);
    let mut kept: Vec<u32> =
        stores.chunks(2).filter(|store| !(TIMERS + 0x400..TIMERS + 0x420).contains(&store[0]) && store[1] != 0x8_0008).flatten().copied().collect();
    kept.extend(rest);
    kept
}

/// Each call in each state, with everything allowed and full, with each sender's leave withdrawn, and with the state's time
/// used up. They have no wanted outcome of their own: a fault has to change one.
fn matrix(m: &Machine) -> Rows {
    let mut rows = Rows::new();
    for state in (0..=State::Damaged as u32).chain([1234]) {
        for call in 0..7 {
            for case in 0..5 {
                let budget = match case {
                    1 => 0,
                    2 => 1,
                    _ => LIMIT,
                };
                m.reset();
                let outcome = m.leaves().and_then(|()| {
                    let first = if state == State::Charging as u32 { 1 << 31 | (NOW + 2) } else { 0 };
                    m.stock.write_words(WORDS + wire::FIRST_LIMIT, &[first, state, budget, NOW - 3]);
                    match case {
                        3 => m.call(Entry::SetLeave, &[7, 0])?,
                        4 => m.stock.set_register(registers::PORT_7_LEVEL, !registers::NOT_FULL),
                        _ => {}
                    }
                    match call {
                        5 => m.tick(NOW + 1),
                        6 => m.call(Entry::Start, &[30, FREQUENCY, WAIT_TICKS, 0]),
                        task => m.call(Entry::Run, &[task, LIMIT]),
                    }
                });
                rows.insert(format!("state {state}, call {call}, case {case}"), outcome.map(|()| m.outcome()));
            }
        }
    }
    rows
}

fn charging(machine: &Machine, then: impl Fn() -> Result<(), String>) -> Result<Vec<u32>, String> {
    machine.start(10)?;
    machine.stock.take_writes();
    machine.stock.take_masks();
    then()?;
    Ok(machine.outcome())
}

/// A start that has to leave the pin low.
fn refused(machine: &Machine, before: impl Fn()) -> Result<Vec<u32>, String> {
    machine.reset();
    machine.leaves()?;
    machine.run(Task::Request)?;
    before();
    machine.call(Entry::Start, &[10, FREQUENCY, WAIT_TICKS, 0])?;
    Ok(without_programming(machine.outcome()))
}

fn rows(memory: &[u8], code: &[u32], identity: usize) -> Rows {
    let machine = Machine::new(memory, code, Service::Sound);
    let m = &machine;
    let late = NOW + 10;
    let mut rows = Rows::new();
    let mut row = |name: &str, outcome| rows.insert(name.to_owned(), outcome);
    for percent in [1, 10, 30, 99] {
        row(&format!("charge at {percent}"), m.charge(percent));
    }
    // Stock's timer service links the timer to another when that field of the pulse is 1.
    m.stack.set(1);
    row("charge over a stack of ones", m.charge(10));
    m.stack.set(UNTOUCHED);
    row("charging: a tick before the limit", charging(m, || m.tick(NOW + 1)));
    row("charging: the last tick before the limit", charging(m, || m.tick(NOW + LIMIT - 1)));
    row("charging: a poll before full", charging(m, || m.run(Task::Poll)));
    row("charging: another start", charging(m, || m.call(Entry::Start, &[10, FREQUENCY, WAIT_TICKS, 0])));
    row("charging: another request", charging(m, || m.run(Task::Request)));
    row("charging: the limit's tick", charging(m, || m.tick(NOW + LIMIT)));
    row("charging: a tick past the limit", charging(m, || m.tick(NOW + LIMIT + 90)));
    row("charging: a damaged first limit", charging(m, || {
        m.stock.write_words(WORDS + wire::FIRST_LIMIT, &[NOW + 9000]);
        m.tick(NOW + 1)
    }));
    row("charging: a damaged state", charging(m, || {
        m.stock.write_words(WORDS + wire::STATE, &[1234]);
        m.tick(NOW + 1)
    }));
    row("charging: the tick after a withdrawn leave", charging(m, || {
        m.call(Entry::SetLeave, &[LENS_1, 0])?;
        m.tick(late)
    }));
    row("charging: the tick after the flash closed", charging(m, || {
        m.stock.set_register(registers::PORT_3_LEVEL, !registers::FLASH_OPEN);
        m.tick(late)
    }));
    row("charging: words outside the entries' types", charging(m, || {
        [5, 6, u32::MAX].into_iter().try_for_each(|task| m.call(Entry::Run, &[task, LIMIT]))?;
        [8, 12, 16, u32::MAX].into_iter().try_for_each(|sender| m.call(Entry::SetLeave, &[sender, 0]))
    }));
    row("charging: a damaged time left", charging(m, || {
        m.stock.write_words(WORDS + wire::BUDGET, &[Allowance::MOST.0 + 1]);
        m.tick(NOW + 1)
    }));
    row("charging: a damaged state, then the task", charging(m, || {
        m.stock.write_words(WORDS + wire::STATE, &[1234]);
        m.run(Task::Hold)
    }));
    row("requests outside the type", {
        m.reset();
        m.leaves()
            .and_then(|()| [0, Allowance::MOST.0 + 1, u32::MAX].into_iter().try_for_each(|limit| m.call(Entry::Run, &[Task::Request as u32, limit])))
            .map(|()| m.outcome())
    });
    row("charging: core 1", charging(m, || {
        // The same words under core 1's identity, movw rt, #0x4004, and at another place, since Unicorn keeps translated code.
        let mut code = code.to_vec();
        if code[identity] & 0xffff_0fff == 0xe304_0003 {
            code[identity] += 1;
        }
        m.stock.write_words(CORE1_CODE, &code);
        m.stock.write_words(CORE1_CODE + 4 * Entry::Tail as u32, &[BX_LR]);
        let call = |entry: Entry, arguments: &[u32]| m.at(CORE1_CODE + 4 * entry as u32, arguments);
        call(Entry::Tick, &[])?;
        for task in [Task::Request, Task::Hold, Task::Poll, Task::Fired, Task::End] {
            call(Entry::Run, &[task as u32, LIMIT])?;
        }
        call(Entry::Start, &[10, FREQUENCY, WAIT_TICKS, 0])
    }));
    row("charging: the task after a withdrawn leave", charging(m, || {
        m.call(Entry::SetLeave, &[LENS_1, 0])?;
        m.run(Task::Hold)
    }));
    let fill = || m.stock.set_register(registers::PORT_7_LEVEL, !registers::NOT_FULL);
    row("charging: full", charging(m, || {
        fill();
        m.run(Task::Poll)
    }));
    for (name, now) in [("the third tick", NOW + 3), ("the fourth tick", NOW + 4)] {
        row(&format!("charging: full, {name}"), charging(m, || {
            fill();
            m.tick(now)
        }));
    }
    row("charging: full at the limit's tick", charging(m, || {
        fill();
        m.tick(NOW + LIMIT)
    }));
    row("charging: end", charging(m, || m.run(Task::End)));
    // The task's own stop of the timer is stock's store again.
    let settled = |then: &dyn Fn() -> Result<(), String>| {
        charging(m, || {
            m.tick(NOW + LIMIT)?;
            m.run(Task::Hold)?;
            m.stock.take_writes();
            m.stock.take_masks();
            then()
        })
    };
    row("limit's tick, then the task", settled(&|| Ok(())));
    row("limit's tick, then a new request", settled(&|| {
        m.run(Task::Request)?;
        m.call(Entry::Start, &[10, FREQUENCY, WAIT_TICKS, 0])
    }));
    row("fired", charging(m, || {
        fill();
        m.run(Task::Poll)?;
        m.stock.take_writes();
            m.stock.take_masks();
        m.run(Task::Fired)
    }));
    row("idle: a tick", {
        m.reset();
        m.leaves().and_then(|()| m.tick(late)).map(|()| m.outcome())
    });
    row("cleared words", {
        m.reset();
        m.run(Task::Request).and_then(|()| m.call(Entry::Start, &[10, FREQUENCY, WAIT_TICKS, 0])).map(|()| m.outcome())
    });
    row("level 0", m.start(0).map(|()| m.outcome()));
    row("level 100", m.start(100).map(|()| m.outcome()));
    row("the flash is closed", refused(m, || m.stock.set_register(registers::PORT_3_LEVEL, !registers::FLASH_OPEN)));
    row("the second limit is taken", refused(m, || m.stock.write_words(SECOND_LIMIT, &[1 << 31 | 9000])));
    row("the pulse timer is taken", {
        // The other owner's handle stays.
        let outcome = refused(m, || m.stock.write_words(CHANNEL_HANDLE, &[99]));
        if m.stock.words(CHANNEL_HANDLE, 1) == [99] { outcome } else { Err("the other owner lost its timer".into()) }
    });
    for (name, outcome) in matrix(m) {
        row(&name, outcome);
    }
    row("the first limit reads otherwise", limit_reads(memory, code, WORDS + wire::FIRST_LIMIT, 1 << 31 | 9000));
    row("the second limit reads otherwise", limit_reads(memory, code, SECOND_LIMIT, 0));
    row("settings outside the type", {
        let settings = [[0, WAIT_TICKS, 0], [256, WAIT_TICKS, 0], [FREQUENCY, 0, 0], [FREQUENCY, 41, 0], [FREQUENCY, u32::MAX, 0], [FREQUENCY, WAIT_TICKS, 1]];
        m.reset();
        m.leaves()
            .and_then(|()| m.run(Task::Request))
            .and_then(|()| settings.into_iter().try_for_each(|[frequency, wait, restart]| m.call(Entry::Start, &[10, frequency, wait, restart])))
            .map(|()| m.outcome())
    });
    row("the pulse timer is not programmed", refused(&Machine::new(memory, code, Service::ProgramFails), || {}));
    row("the wait fails", refused(m, || m.stock.write_words(IN_WAIT, &[1])));
    row("a leave goes during the wait", refused(m, || m.stock.write_words(IN_WAIT, &[0, WORDS + wire::LEAVES, LENS_1_GONE[0]])));
    row("the flash closes during the wait", refused(m, || m.stock.write_words(IN_WAIT, &[0, registers::PORT_3_LEVEL, !registers::FLASH_OPEN])));
    row("tasks outside the type while a charge waits", {
        m.reset();
        m.leaves()
            .and_then(|()| m.run(Task::Request))
            .and_then(|()| (5..12).chain([u32::MAX]).try_for_each(|task| m.call(Entry::Run, &[task, LIMIT])))
            .map(|()| m.outcome())
    });
    row("the state changes during the wait", refused(m, || m.stock.write_words(IN_WAIT, &[0, WORDS + wire::STATE, State::Idle as u32])));
    rows
}

/// The deepest stack the tick uses, in bytes.
fn tick_stack(memory: &[u8], code: &[u32]) -> Result<u32, String> {
    let machine = Machine::new(memory, code, Service::Sound);
    let bottom = STACK_TOP - STACK_BYTES;
    let mut most = 0;
    for now in [NOW + 1, NOW + LIMIT] {
        machine.start(10)?;
        machine.tick(now)?;
        let untouched = 4 * machine.stock.words(bottom, STACK_BYTES as usize / 4).iter().take_while(|&&word| word == UNTOUCHED).count() as u32;
        // The probe's own frame is nine words.
        most = most.max(STACK_BYTES - untouched - 36);
    }
    Ok(most)
}

/// The words whose loss no row notices, each with its reason. A new link needs a new list.
const UNNOTICED: [(u32, u32, &str); 33] = [
    (0xb2_71a8, 0xe28d_b008, FRAME_POINTER),
    (0xb2_71e8, 0xe1a0_b00d, FRAME_POINTER),
    (0xb2_71ec, 0xe590_1000, "r1 holds the state already, at both callers"),
    (0xb2_7228, 0xe1a0_b00d, FRAME_POINTER),
    (0xb2_7248, 0xf57f_f04f, BARRIER),
    (0xb2_7274, 0xe28d_b008, FRAME_POINTER),
    (0xb2_7284, 0x23e0_2000, "saturates the time used, which wraps after 2^32 - 1 ticks with the pin high"),
    (0xb2_72f8, 0x258d_3004, "a time left above the longest: r1 already holds Damaged for this call, and the next call reads the same word and finds it again"),
    (0xb2_7348, 0xe3a0_4000, UNREAD_ANSWER),
    (0xb2_7380, 0xea00_005a, "falls into the compare of r1 with 1: r1 is 0 after the stop, and a level word with bit 2 set without one"),
    (0xb2_7384, 0xe3a0_4000, UNREAD_ANSWER),
    (0xb2_73dc, 0xf57f_f04f, BARRIER),
    (0xb2_7424, 0xe3a0_4000, ANSWER_IS_ZERO),
    (0xb2_743c, 0xe28d_0004, STATE_STANDS),
    (0xb2_7444, 0xe59d_1004, "only whether r1 is 2 counts: the call at 0xb27440 leaves 0, the load gives 6 or 8"),
    (0xb2_744c, 0x1300_4001, "r4 is not 0 already, and the caller tests only that"),
    (0xb2_7454, 0xe28d_0004, STATE_STANDS),
    (0xb2_7458, 0xe3a0_1008, "r1 is 8 already, by the compare at 0xb2734c"),
    (0xb2_7484, 0xea00_0019, "runs the hold a second time, which finds the state the first one left"),
    (0xb2_74a0, 0xe3a0_4000, ANSWER_IS_ZERO),
    (0xb2_74a8, 0xe3a0_4000, ANSWER_IS_ZERO),
    (0xb2_74d4, 0xe3a0_4000, ANSWER_IS_ZERO),
    (0xb2_751c, 0xe3a0_4000, ANSWER_IS_ZERO),
    (0xb2_7578, 0xe354_0000, NO_SLOT),
    (0xb2_757c, 0x0a00_0005, NO_SLOT),
    (0xb2_7590, 0xe3a0_0000, "r0 is 0 already: stock's free answers 0 for a handle it knows"),
    (0xb2_75a8, 0xe1a0_b00d, FRAME_POINTER),
    (0xb2_7668, 0xe1a0_b00d, FRAME_POINTER),
    (0xb2_7688, 0xf57f_f04f, BARRIER),
    (0xb2_7720, 0xe58d_7004, "stock's take stores the handle when it answers 0, and else the word is not used"),
    (0xb2_7728, 0xe350_0000, "stock's take returns with the flags of the same compare, 0x64fc5c"),
    (0xb2_772c, 0x1a00_0017, "a refused take leaves the handle 0, which the test at 0xb27734 catches"),
    (0xb2_7738, 0x0a00_0014, "stock's take never answers 0 with a handle of 0"),
];
const BARRIER: &str = "a barrier: Unicorn has no store buffer";
const FRAME_POINTER: &str = "sets up the frame pointer, which this function does not read";
const STATE_STANDS: &str = "the state stored by the call is the one that stands; the store goes to the caller's step, which is not read again";
const UNREAD_ANSWER: &str = "clears the answer of a step whose caller does not read it";
const ANSWER_IS_ZERO: &str = "r4 is 0 already for every task's step, by 0xb27308 and 0xb2730c";
const NO_SLOT: &str = "stock's stop and free refuse a handle of 0";

fn main() -> ExitCode {
    let path = std::env::args().nth(1).expect("charger-compare MEMORY");
    let memory = std::fs::read(path).expect("MEMORY is readable");
    let mut code: Vec<u32> = LINKED.chunks(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect();
    // mrc p14, 0, rt, c2, c0, 0, which Unicorn answers otherwise than core 0: movw rt, #0x4003.
    let identity: Vec<usize> = (0..code.len()).filter(|&at| code[at] & 0xffff_0fff == 0xee12_0e10).collect();
    assert_eq!(identity.len(), 1, "one read of the core's identity");
    let identity = identity[0];
    code[identity] = 0xe304_0003 | code[identity] & 0xf000;

    let mut wrong = 0;
    let machine = Machine::new(&memory, &code, Service::Sound);
    let different: Vec<u32> = (1..=99).filter(|&percent| { let stock = machine.stock_charge(percent); stock.is_err() || stock != machine.charge(percent) }).collect();
    println!("start and stop at 1 to 99 percent: {} equal to stock's, {different:?} different", 99 - different.len());
    if let Some(&percent) = different.first() {
        println!("  stock {:x?}\n  owned {:x?}", machine.stock_charge(percent), machine.charge(percent));
    }
    wrong += different.len();

    let (mut equal, mut without_pulse) = (0, 0);
    for frequency in 1..=255u32 {
        machine.stock.write(ITEMS + 0x121a, &[frequency as u8]);
        for percent in [10, 30] {
            let stock = machine.stock_charge(percent);
            let owned = machine
                .started(percent, frequency)
                .and_then(|()| machine.run(Task::End))
                .map(|()| machine.stores());
            let has = |stores: &Result<Vec<u32>, String>, wanted: [u32; 2]| stores.as_ref().is_ok_and(|stores| stores.chunks(2).any(|store| store == wanted));
            if stock.is_ok() && stock == owned {
                equal += 1;
            } else if owned.is_ok() && !has(&stock, [TIMERS, 0x8_0008]) && !has(&owned, [registers::PORT_7_OUTPUT, 0x10_0010]) {
                without_pulse += 1;
            } else {
                wrong += 1;
                println!("frequency {frequency} at {percent} percent:\n  stock {stock:x?}\n  owned {owned:x?}");
            }
        }
    }
    machine.stock.write(ITEMS + 0x121a, &[FREQUENCY as u8]);
    println!("frequencies 1 to 255 at 10 and 30 percent: {equal} equal to stock's, {without_pulse} without a pulse and not charged");

    for (level, full) in [(u32::MAX, false), (!registers::NOT_FULL, true)] {
        machine.reset();
        machine.stock.set_register(registers::PORT_7_LEVEL, level);
        machine.stock.write_words(STOCK_POLLS, &[7]);
        let answer = machine.stock.call(STOCK_FULL, &[DESCRIPTOR]).map(|_| machine.stock.words(STOCK_POLLS, 1)[0] == 0);
        if answer.as_ref().ok() != Some(&full) {
            wrong += 1;
            println!("full at level {level}: stock {:?}", answer.map_err(|fault| fault.0));
        }
    }
    machine.reset();
    machine.stock.write_words(CHANNEL_HANDLE, &[99]);
    let stock_starts = machine.stock.call(STOCK_START, &[DESCRIPTOR, 10]).is_ok() && machine.stores().chunks(2).any(|store| store == [registers::PORT_7_OUTPUT, 0x10_0010]);
    println!("stock without its pulse timer sets the pin high: {stock_starts}");

    let sound = rows(&memory, &code, identity);
    let wanted = wanted();
    for (name, row) in &wanted {
        let holds = sound.get(name) == Some(row);
        println!("{name}: {}", if holds { "holds" } else { "differs" });
        if !holds {
            wrong += 1;
            println!("  wanted {row:x?}\n  owned  {:x?}", sound.get(name));
        }
    }
    match tick_stack(&memory, &code) {
        Ok(bytes) => println!("tick: {bytes} bytes of stack"),
        Err(error) => {
            wrong += 1;
            println!("tick: {error}");
        }
    }
    if wrong != 0 {
        return ExitCode::FAILURE;
    }

    let faults: Vec<(usize, u32)> = (0..code.len())
        .filter(|&at| at != Entry::Tail as usize && code[at] != NOP)
        .flat_map(|at| [Some((at, NOP)), (code[at] >> 28 < 14).then_some((at, code[at] ^ 1 << 28))])
        .flatten()
        .collect();
    let threads = std::thread::available_parallelism().map_or(1, |count| count.get().min(8));
    let mut missed: Vec<(u32, u32, u32)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|worker| {
                let (faults, code, memory, sound) = (&faults, &code, &memory, &sound);
                scope.spawn(move || {
                    let mut missed = Vec::new();
                    for &(at, fault) in faults.iter().skip(worker).step_by(threads) {
                        let code_word = code[at];
                        let mut code = code.clone();
                        code[at] = fault;
                        if rows(memory, &code, identity) == *sound {
                            missed.push((CODE + 4 * at as u32, code_word, fault));
                        }
                    }
                    missed
                })
            })
            .collect();
        workers.into_iter().flat_map(|worker| worker.join().expect("a worker ends")).collect()
    });
    missed.sort_unstable();
    let found = faults.len() - missed.len();
    let mut unsound = 0;
    let mut lines = Vec::new();
    println!("single-word faults: {found} noticed, {} not", missed.len());
    for &(address, word, fault) in &missed {
        let reason = UNNOTICED.iter().find(|known| (known.0, known.1) == (address, word)).map(|known| known.2);
        unsound += usize::from(reason.is_none());
        println!("  {address:#010x}: {word:08x} as {fault:08x}: {}", reason.unwrap_or("NO REASON"));
        lines.push(format!("{{\"address\":\"{address:#010x}\",\"word\":\"{word:08x}\",\"as\":\"{fault:08x}\",\"reason\":\"{}\"}}", reason.unwrap_or("")));
    }
    for known in UNNOTICED.iter().filter(|known| !missed.iter().any(|fault| (fault.0, fault.1) == (known.0, known.1))) {
        unsound += 1;
        println!("  {:#010x}: {:08x} has a reason and is noticed", known.0, known.1);
    }
    if let Some(result) = std::env::var_os("XM1_RUN_RESULT").map(std::path::PathBuf::from) {
        let rows: Vec<String> = wanted.keys().map(|name| format!("\"{name}\"")).collect();
        let record = format!(
            "{{\"holds\":{},\"levels_equal_to_stock\":99,\"rows\":[{}],\"faults_noticed\":{found},\"faults_not_noticed\":[\n{}\n]}}\n",
            unsound == 0, rows.join(","), lines.join(",\n")
        );
        std::fs::write(result.join("charger-compare.json"), record).expect("the result is writable");
        std::fs::write(result.join("charger.bin"), LINKED).expect("the result is writable");
    }
    ExitCode::from(u8::from(unsound != 0))
}
