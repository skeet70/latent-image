//! Runs the picture watch's link from its two places in stock's recording task over that task's recorded messages and
//! notices: a sound picture must pass unchanged. Then each fault, against effects written out here, and one-word faults.
use fujimod_emulator_cpu::{Cpu, Hook, HookRange, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, replay::{UNDEFINED, fault, get, on_threads, put, sections, set, words}};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::BTreeSet, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "picture-watch-replay LINK_ELF FINE_RECORDING OUTPUT_JSON RECORDING...";
const RAM_BYTES: usize = 0x2000000;
const UNCACHED: u32 = 0x40000000;
const SCRATCH: u32 = 0x60000000;
const END: u32 = SCRATCH;
const MESSAGE: u32 = SCRATCH + 0x1000;
const PAYLOAD: u32 = SCRATCH + 0x2000;
const STACK: u32 = SCRATCH + 0x20000;
const RETURN: u32 = 0xe12fff1e;

const RECEIVE_CALL: u32 = 0xe00aac;
const AFTER_RECEIVE: u32 = RECEIVE_CALL + 4;
const NOTICE_ENTRY: u32 = 0xdcb6c0;
const PIECE: (u32, u32) = (0xf99ad0, 0xf9c740);
/// Places of stock's handlers that hold our code.
const RETIRED: [(u32, u32); 7] = [(0xe1357c, 0xe1399c), (0xe139b0, 0xe14268), (0xe1557c, 0xe15a3c), (0xe16d34, 0xe171ec), (0xe17c58, 0xe17f70), (0xe195a0, 0xe198b4), (0xe1b410, 0xe1bac4)];
const EXTENTS: [(u32, u32); 11] = [
    (RECEIVE_CALL, AFTER_RECEIVE), (NOTICE_ENTRY, NOTICE_ENTRY + 4), TABLE, PIECE,
    RETIRED[0], RETIRED[1], RETIRED[2], RETIRED[3], RETIRED[4], RETIRED[5], RETIRED[6],
];
const RESTART: u32 = 0xf9c720;
/// Where the link puts `xm1_lost_devices` until its owner is linked.
const LOST_DEVICES: u32 = RESTART + 4;
const BUSY: u32 = RESTART + 8;
const UNSAVED: u32 = RESTART + 16;
const SAVED: u32 = RESTART + 12;
/// The fault path clears it.
const PICTURE_ENDED: u32 = 0xb20cb0;
const RECEIVE: u32 = 0x725318;
const SEND: u32 = 0x72503c;
const SEND_NOTICE: u32 = 0x72b680;
const NEXT_NAME: u32 = 0xf08f00;
const TICK: u32 = 0xc0800;
const SHUTTER: u32 = 0xb20fc0;
const INTERFACE: u32 = 1;
/// Root's answer to the half press. 1: it takes the picture.
const NEXT_SHOT: u32 = 0xbf19a8;
const STATES: u32 = 0x1545850;
const LENS_MOVES: [u32; 2] = [0x942b90, 0x942b94];
const CURRENT_TASK: u32 = 0x723cb8;
const SHORT_LENS_END: u32 = 0x152c984;
const PICTURE_SETTINGS: u32 = 0x1529fb4;
const FILE_LIMIT: u32 = 1_600;
const SETTINGS: u32 = SCRATCH + 0x3000;
/// SR+'s scene recognition, and its flags with bit 10 for several exposures.
const RECOGNITION: u32 = 0x9168d8;
const SCENE_FLAGS: u32 = 0x9168e0;
/// Machine 20's words in stock's table, with stock's handlers in this image.
const TABLE: (u32, u32) = (0xe3bf34, 0xe3c0b0);

const QUEUE: u32 = 3;
const FOREVER: u32 = u32::MAX;
const TIMED_OUT: u32 = -50i32 as u32;
const UNITS_PER_TICK: u32 = 10;

const PICTURE: u32 = 0x2381;
const ACCEPTED: u16 = 0x837;
const REFUSED: u16 = 0x838;
const DONE: u16 = 0x816;
const SERIES_DONE: u16 = 0x842;
const FAILED: u16 = 0x906;
/// Stands for the unit's own callback in the expected effects.
const LENS_CALLBACK: u32 = 0x4c454e53;
const LENS_END: u32 = 0x3203_4203;

#[derive(Clone, Debug, Serialize)]
enum Step {
    Message(u16, Vec<u32>),
    /// The receive itself fails.
    Status(u32),
    /// Stock calls its notice function.
    Notice(u16, u32),
    Wait(u32),
    Machine(u32, u16),
    Shutter(u32),
    NextName(u32),
    LostDevices(u32),
    LensMoves([u32; 2]),
    ShortLensEnd(u32),
    Mode(u32),
    Recognition([u32; 3]),
    /// Stock calls its notice function from another task.
    NoticeFrom(u32, u16, u32),
    NextShot(u32),
    ReadRestart,
    ReadBusy,
    ReadUnsaved,
    ReadSaved,
    ReadEnded,
    /// Lens control calls back.
    LensClosed,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Effect { Handed(u32, u16, Vec<u32>), Notice(u32, u32), Send(u32, u32, Vec<u32>), Restart(u32), Busy(u32), Unsaved(u32), Saved(u32), Ended(u32) }
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Seen { effects: Vec<Effect>, waits: Vec<u32>, state: Vec<u32> }
type Script = Vec<(Step, Vec<Effect>)>;

struct State { task: u32, lens_callback: Option<u32>, due: u32, event: Option<(u32, u16, Vec<u32>)>, next_name: u32, idle: bool, effects: Vec<Effect>, waits: Vec<u32>, instructions: usize, lowest: u32, executed: BTreeSet<u32>, failure: Option<String> }
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State> }
/// The CPU drops first: its hooks and mappings point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, data: (u32, Vec<u8>), _context: Box<Context>, _ram: Backing }

unsafe fn parts<'a>(data: *mut c_void) -> (&'a dyn Cpu, &'a mut State) {
    let context = unsafe { &*data.cast::<Context>() };
    unsafe { (&*context.cpu, &mut *(*context.state).get()) }
}
fn fail(cpu: &dyn Cpu, state: &mut State, what: String) { state.failure.get_or_insert(what); let _ = cpu.stop(); }

/// A message's first word: its code, the sender and this task.
fn header(code: u16) -> u32 { u32::from(code) | QUEUE << 24 | if code & 0xff00 == 0x200 { INTERFACE << 16 } else { 0 } }
fn receive(cpu: &dyn Cpu, state: &mut State) -> Result<()> {
    let [queue, message, timeout] = [0, 1, 2].map(|register| get(cpu, arm::CORE[register]));
    let (queue, message, timeout) = (queue?, message?, timeout?);
    if (queue, message) != (QUEUE, MESSAGE) { return Err(format!("receives from {queue:#x} into {message:#x}")); }
    state.waits.push(timeout);
    if let Some((status, code, payload)) = state.event.take() {
        put(cpu, MESSAGE, &[header(code), payload.len() as u32 * 4, PAYLOAD])?;
        put(cpu, PAYLOAD, &payload)?;
        return set(cpu, arm::CORE[0], status);
    }
    let now = words(cpu, TICK, 4)?[0];
    let left = state.due.wrapping_sub(now);
    if timeout != FOREVER && timeout % UNITS_PER_TICK != 0 { return Err(format!("waits {timeout} units")); }
    if timeout != FOREVER && timeout / UNITS_PER_TICK <= left {
        put(cpu, TICK, &[now.wrapping_add(timeout / UNITS_PER_TICK)])?;
        return set(cpu, arm::CORE[0], TIMED_OUT);
    }
    put(cpu, TICK, &[state.due])?;
    state.idle = true;
    cpu.stop()
}
unsafe fn stub(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    let done = match address as u32 {
        RECEIVE => receive(cpu, state),
        SEND => get(cpu, arm::CORE[0]).and_then(|queue| {
            let message = words(cpu, get(cpu, arm::CORE[1])?, 12)?;
            let mut payload = if message[1] == 0 { Vec::new() } else { words(cpu, message[2], message[1] as usize)? };
            if message[0] == LENS_END && message[1] == 16 && state.lens_callback.is_none_or(|known| known == payload[0]) { state.lens_callback = Some(std::mem::replace(&mut payload[0], LENS_CALLBACK)); }
            state.effects.push(Effect::Send(queue, message[0], payload));
            Ok(())
        }),
        SEND_NOTICE => get(cpu, arm::CORE[0]).and_then(|at| words(cpu, at, 8)).map(|notice| state.effects.push(Effect::Notice(notice[0], notice[1]))),
        NEXT_NAME => set(cpu, arm::CORE[0], state.next_name),
        CURRENT_TASK => set(cpu, arm::CORE[0], state.task),
        _ => cpu.stop(),
    };
    if let Err(error) = done { fail(cpu, state, error); }
}
unsafe fn trace(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    state.instructions += 1;
    state.executed.insert(address as u32);
    match get(cpu, arm::CORE[13]) { Ok(stack) => state.lowest = state.lowest.min(stack), Err(error) => fail(cpu, state, error) }
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }
type Link = [(u32, Vec<u8>)];

impl Guest {
    fn open(link: &Link, mutation: Option<Mutation>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        for base in [0, UNCACHED] { unsafe { cpu.map_backing(u64::from(base), RAM_BYTES, 7, NonNull::new(ram.as_ptr()).ok_or("null RAM")?)? }; }
        cpu.map_zeroed(u64::from(SCRATCH), 0x30000, 7)?;
        let state = Box::new(UnsafeCell::new(State { task: QUEUE, lens_callback: None, due: 0, event: None, next_name: 1, idle: false, effects: Vec::new(), waits: Vec::new(), instructions: 0, lowest: STACK, executed: BTreeSet::new(), failure: None }));
        let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
        let data = (&raw mut *context).cast();
        let stubs = [RECEIVE, SEND, SEND_NOTICE, NEXT_NAME, CURRENT_TASK, AFTER_RECEIVE, END];
        unsafe {
            for at in stubs.map(u64::from) { cpu.install_hook(Hook::Instruction { callback: stub, data, range: HookRange::Inclusive { begin: at, end: at } })?; }
            for (start, end) in EXTENTS { cpu.install_hook(Hook::Instruction { callback: trace, data, range: HookRange::Inclusive { begin: u64::from(start), end: u64::from(end - 1) } })?; }
        }
        for (start, end) in EXTENTS { put(&*cpu, start, &vec![UNDEFINED; ((end - start) / 4) as usize])?; }
        for (address, bytes) in link { cpu.write_memory(u64::from(*address), bytes)?; }
        for at in stubs { put(&*cpu, at, &[RETURN])?; }
        if let Some(Mutation { address, word }) = mutation { put(&*cpu, address, &[word])?; }
        let data = link.iter().filter(|(address, _)| (PIECE.0..RESTART).contains(address)).max_by_key(|(address, _)| *address).ok_or("the link has no state")?.clone();
        Ok(Self { cpu, state, data, _context: context, _ram: ram })
    }
    fn reset(&mut self, tick: u32) -> Result<()> {
        self.cpu.write_memory(u64::from(self.data.0), &self.data.1)?;
        self.state.get_mut().next_name = 1;
        for (address, value) in [(TICK, tick), (SHUTTER, 0), (RESTART, 0), (LOST_DEVICES, 0), (BUSY, 7), (UNSAVED, 7), (SAVED, 0), (PICTURE_ENDED, 0), (NEXT_SHOT, 0x0123_0601), (LENS_MOVES[0], 0), (LENS_MOVES[1], 0), (SHORT_LENS_END, 0), (PICTURE_SETTINGS, SETTINGS), (SETTINGS, 34), (RECOGNITION, 0), (SCENE_FLAGS, 0x400)] { put(&*self.cpu, address, &[value])?; }
        for (machine, value) in [(20, 0), (21, 9), (77, 0), (78, 7)] { self.machine(machine, value)?; }
        Ok(())
    }
    fn machine(&self, machine: u32, value: u16) -> Result<()> { self.cpu.write_memory(u64::from(STATES + 2 * machine), &value.to_le_bytes()) }

    fn call(&mut self, entry: u32, arguments: [u32; 3]) -> Result<()> {
        let cpu = &*self.cpu;
        self.state.get_mut().idle = false;
        set(cpu, arm::CPSR, 0x13)?;
        for register in 4..12 { set(cpu, arm::CORE[register], 0x4b00 + register as u32)?; }
        for (register, value) in arguments.into_iter().enumerate() { set(cpu, arm::CORE[register], value)?; }
        for (register, value) in [(13, STACK), (14, END)] { set(cpu, arm::CORE[register], value)?; }
        let exit = cpu.run(Run { begin: u64::from(entry), until: None, watchdog_us: 0, instructions: Some(2_000_000) });
        let state = self.state.get_mut();
        if let Some(failure) = state.failure.take() { return Err(failure); }
        exit.map_err(|error| error.to_string())?;
        if state.idle { return Ok(()); }
        if get(cpu, arm::PC)? != if entry == RECEIVE_CALL { AFTER_RECEIVE } else { END } { return Err("does not return".into()); }
        for register in 4..12 { if get(cpu, arm::CORE[register])? != 0x4b00 + register as u32 { return Err(format!("changes r{register}")); } }
        if get(cpu, arm::CORE[13])? != STACK { return Err("moves the stack".into()); }
        if entry == RECEIVE_CALL {
            let message = words(cpu, MESSAGE, 12)?;
            if message[2] != PAYLOAD { return Err("moves the payload".into()); }
            if message[0] != header(message[0] as u16) { return Err(format!("names other tasks: {:#x}", message[0])); }
            let handed = Effect::Handed(get(cpu, arm::CORE[0])?, message[0] as u16, words(cpu, PAYLOAD, message[1] as usize)?);
            state.effects.push(handed);
        }
        Ok(())
    }
    fn receive(&mut self, after: u32, event: Option<(u32, u16, Vec<u32>)>) -> Result<()> {
        let now = words(&*self.cpu, TICK, 4)?[0];
        let state = self.state.get_mut();
        (state.due, state.event) = (now.wrapping_add(after), event);
        self.call(RECEIVE_CALL, [QUEUE, MESSAGE, FOREVER])
    }
    fn step(&mut self, step: &Step) -> Result<Seen> {
        match step {
            Step::Message(code, payload) => self.receive(0, Some((0, *code, payload.clone())))?,
            Step::Status(status) => self.receive(0, Some((*status, 0, Vec::new())))?,
            Step::Notice(code, number) => self.call(NOTICE_ENTRY, [u32::from(*code), *number, 0])?,
            Step::NoticeFrom(task, code, number) => {
                self.state.get_mut().task = *task;
                let called = self.call(NOTICE_ENTRY, [u32::from(*code), *number, 0]);
                self.state.get_mut().task = QUEUE;
                called?;
            }
            Step::Wait(ticks) => self.receive(*ticks, None)?,
            Step::Machine(machine, value) => self.machine(*machine, *value)?,
            Step::LensClosed => {
                let callback = self.state.get_mut().lens_callback.ok_or("the lens got no callback")?;
                self.call(callback, [0, 0, 0])?;
            }
            Step::Shutter(word) => put(&*self.cpu, SHUTTER, &[*word])?,
            Step::NextName(answer) => self.state.get_mut().next_name = *answer,
            Step::LensMoves(moves) => put(&*self.cpu, LENS_MOVES[0], moves)?,
            Step::ShortLensEnd(word) => put(&*self.cpu, SHORT_LENS_END, &[*word])?,
            Step::NextShot(word) => put(&*self.cpu, NEXT_SHOT, &[*word])?,
            Step::Mode(number) => put(&*self.cpu, SETTINGS, &[*number])?,
            Step::Recognition(words) => put(&*self.cpu, RECOGNITION, words)?,
            Step::LostDevices(word) => put(&*self.cpu, LOST_DEVICES, &[*word])?,
            Step::ReadRestart => { let word = words(&*self.cpu, RESTART, 4)?[0]; self.state.get_mut().effects.push(Effect::Restart(word)); }
            Step::ReadSaved => { let word = words(&*self.cpu, SAVED, 4)?[0]; self.state.get_mut().effects.push(Effect::Saved(word)); }
            Step::ReadEnded => {
                let word = words(&*self.cpu, PICTURE_ENDED, 4)?[0];
                put(&*self.cpu, PICTURE_ENDED, &[0])?;
                self.state.get_mut().effects.push(Effect::Ended(word));
            }
            Step::ReadUnsaved => { let word = words(&*self.cpu, UNSAVED, 4)?[0]; self.state.get_mut().effects.push(Effect::Unsaved(word)); }
            Step::ReadBusy => { let word = words(&*self.cpu, BUSY, 4)?[0]; self.state.get_mut().effects.push(Effect::Busy(word)); }
        }
        let state = self.state.get_mut();
        Ok(Seen { effects: std::mem::take(&mut state.effects), waits: std::mem::take(&mut state.waits), state: words(&*self.cpu, self.data.0, self.data.1.len())? })
    }
    fn run(&mut self, tick: u32, script: &Script) -> Result<Vec<Seen>> {
        self.reset(tick)?;
        script.iter().enumerate().map(|(index, (step, _))| self.step(step).map_err(|error| format!("step {index}: {error}"))).collect()
    }
}

/// A recording's lines: what the task received, and what stock told the interface.
fn recorded(text: &str) -> Result<Vec<Step>> {
    text.lines().map(|line| {
        let mut fields = line.split(' ');
        let kind = fields.next();
        let numbers = fields.map(|field| u32::from_str_radix(field, 16)).collect::<Result<Vec<_>, _>>().map_err(|error| format!("{line}: {error}"))?;
        match (kind, numbers.as_slice()) {
            (Some("message"), [code, payload @ ..]) => Ok(Step::Message(*code as u16, payload.to_vec())),
            (Some("notice"), [code, number]) => Ok(Step::Notice(*code as u16, *number)),
            _ => Err(format!("unknown line {line}")),
        }
    }).collect()
}
fn sound(step: Step) -> (Step, Vec<Effect>) {
    let effects = match &step {
        Step::Message(code, payload) => vec![Effect::Handed(0, *code, payload.clone())],
        Step::Status(status) => vec![Effect::Handed(*status, 0, Vec::new())],
        Step::Notice(code, number) | Step::NoticeFrom(_, code, number) => vec![Effect::Notice(u32::from(*code), *number)],
        Step::Wait(_) | Step::Machine(..) | Step::Shutter(_) | Step::NextName(_) | Step::NextShot(_) | Step::LostDevices(_) | Step::LensMoves(_) | Step::ShortLensEnd(_) | Step::Mode(_) | Step::Recognition(_) => Vec::new(),
        Step::LensClosed => vec![Effect::Send(3, 0x0332_139a, Vec::new())],
        Step::ReadRestart => vec![Effect::Restart(0)],
        Step::ReadBusy => vec![Effect::Busy(0)],
        Step::ReadUnsaved => vec![Effect::Unsaved(0)],
        Step::ReadSaved => vec![Effect::Saved(0)],
        Step::ReadEnded => vec![Effect::Ended(0)],
    };
    (step, effects)
}
fn notice(code: u16, number: u32) -> Effect { Effect::Notice(u32::from(code), number) }
fn press(number: u32) -> Step { Step::Message(0x206, vec![0x87, 0x9f, 0x81, 0x262, 0, 1, number]) }
fn is_press(step: &Step) -> bool { matches!(step, Step::Message(0x206, payload) if payload.first() == Some(&0x87)) }

/// Machine 20 opens with the press and closes with the frame module's end, as stock's does.
fn with_machine(steps: impl IntoIterator<Item = Step>) -> Script {
    steps.into_iter().flat_map(|step| {
        let after = if is_press(&step) { Some(2) } else if matches!(step, Step::Message(0x9334, _)) { Some(0) } else { None };
        [Some(step), after.map(|state| Step::Machine(20, state))].into_iter().flatten()
    }).map(sound).collect()
}

/// What a part answers, or that it stays silent for its limit.
#[derive(Clone, Copy)]
enum Parts { Answer, Silent, OnlyLiveViewAnswers, LensStaysInMotion }

/// The link's limits in ticks: live view 200, a lens in motion 300, lens 300, lens control 100, lens link 100.
fn switch_off(live_view_runs: bool, parts: Parts) -> Script {
    let stop = Step::Message(0x201, vec![0xe6, 0x81, 0x22b, 0x81, 0x2041]);
    let (accepted, stopped) = (notice(ACCEPTED, 0x2041), notice(DONE, 0x2041));
    let live_view = || vec![Effect::Send(43, 0x2b03_3b25, vec![0xdf6b48, 0, 0]), Effect::Send(43, 0x2b03_3b03, vec![0xdefc10, 3, 2, 0, 0, 0])];
    let by_sensor_task = live_view_runs && matches!(parts, Parts::Answer | Parts::OnlyLiveViewAnswers);
    let lens = if by_sensor_task { Effect::Send(43, 0x2b03_3b05, vec![0xdefb50, 15, 0]) } else { Effect::Send(50, LENS_END, vec![LENS_CALLBACK, 15, 0, 0]) };
    let link = Effect::Send(99, 0x6303_7302, vec![0xde8784, 0, 0, 0, 0, 0]);
    let power = |phase| Step::Message(0x13e7, vec![phase, 0, 0xec6a50]);
    let answered = Effect::Send(2, 0x0203_93e7, Vec::new());
    let ends = |code: u16, words: usize, limit: u32, effects: Vec<Effect>| match parts {
        Parts::Answer => vec![(Step::Message(code, vec![0; words]), effects)],
        Parts::Silent | Parts::OnlyLiveViewAnswers | Parts::LensStaysInMotion => vec![(Step::Wait(limit - 1), Vec::new()), (Step::Wait(1), effects)],
    };
    let mut script = Vec::new();
    if live_view_runs {
        script.push((stop, [vec![accepted], live_view()].concat()));
        if matches!(parts, Parts::OnlyLiveViewAnswers) { script.push((Step::Message(0x139d, vec![0; 5]), vec![stopped])); } else { script.extend(ends(0x139d, 5, 200, vec![stopped])); }
    } else {
        script.push((stop, vec![accepted, stopped]));
    }
    match parts {
        Parts::Answer => {
            for moves in [[1, 0], [0, 1]] { script.push(sound(Step::LensMoves(moves))); script.push(if moves[0] == 1 { (power(1), Vec::new()) } else { sound(Step::Wait(100)) }); }
            script.extend([sound(Step::LensMoves([0, 0])), (Step::Wait(1), vec![lens])]);
            if by_sensor_task {
                script.push((Step::Message(0x139a, vec![0]), vec![Effect::Send(43, 0x2b03_3b01, vec![0xdefd88])]));
                script.push((Step::Message(0x1395, Vec::new()), vec![link]));
            } else {
                script.extend([sound(Step::LensClosed), (Step::Message(0x139a, Vec::new()), vec![Effect::Send(50, 0x3203_4201, Vec::new()), link])]);
            }
        }
        Parts::Silent | Parts::OnlyLiveViewAnswers => {
            script.push((power(1), vec![lens]));
            script.extend(ends(0x139a, 0, 300, vec![link]));
        }
        Parts::LensStaysInMotion => {
            script.extend([sound(Step::LensMoves([1, 1])), (power(1), Vec::new())]);
            script.extend(ends(0x139a, 0, 300, vec![link]));
        }
    }
    script.extend(ends(0x13ea, 0, 100, vec![answered.clone()]));
    script.extend([(power(0), vec![answered]), (Step::Wait(100_000), Vec::new())]);
    script
}

fn after_the_fault(live_view_runs: bool) -> Script {
    let ended = |number| vec![notice(ACCEPTED, number), notice(DONE, number)];
    let request = |code, first, words: usize, number| {
        let mut payload = vec![0x8080_8080; words];
        payload[0] = first;
        payload[words - 1] = number;
        (Step::Message(code, payload), ended(number))
    };
    let refused = |code, payload: Vec<u32>, number| (Step::Message(code, payload), vec![notice(REFUSED, number)]);
    let kept = |code, payload: &[u32]| (Step::Message(code, payload.to_vec()), Vec::new());
    let mut script = vec![
        request(0x206, 0x40, 7, 0x2382),
        refused(0x204, vec![0x9f, 0x202, 1, 0x22c1], 0x22c1),
        refused(0x206, vec![0x87, 0x9f, 0x81, 0x262, 0, 1, 0x2383], 0x2383),
        refused(0x206, vec![0x9a, 0x9f, 0x81, 0x262, 0, 1, 0x2384], 0x2384),
        refused(0x207, vec![0x87, 0x9f, 0x81, 0x262, 0, 1, 0x20c1], 0x20c1),
        (Step::Message(0x205, vec![0x2301, 0x15, 0]), ended(0x2301)),
        kept(0x20a, &[0, 0]), kept(0x212, &[0xa2, 0, 0x2001]), kept(0x209, &[0x87, 0, 0, 0, 0x8080_8080]),
        request(0x200, 0, 5, 0x2001), request(0x202, 0, 2, 0x2081), request(0x203, 0, 4, 0x2401), request(0x209, 0, 5, 0x23c1), request(0x20b, 0, 4, 0x2241),
        request(0x20c, 0, 2, 0x2341), request(0x20d, 0, 2, 0x2281), request(0x20e, 0, 6, 0x2181), request(0x20f, 0, 2, 0x2101), request(0x210, 0, 3, 0x2441), request(0x213, 0, 3, 0x24c1),
        kept(0x1354, &[0, 0, 0, 0, 0, PICTURE]), kept(0x135d, &[PICTURE]), kept(0x136a, &[PICTURE]), kept(0x136c, &[2, PICTURE, 0]), kept(0x9334, &[PICTURE]), kept(0x13a4, &[]),
        (Step::Notice(DONE, PICTURE), Vec::new()), (Step::Notice(FAILED, PICTURE), Vec::new()), sound(Step::Notice(0x82e, 0)),
        (Step::Status(-5i32 as u32), Vec::new()),
        (Step::Wait(100_000), Vec::new()),
    ];
    script.extend(switch_off(live_view_runs, Parts::Answer));
    script
}

/// The FINE shot without its message `lost`. All that does not depend on it comes at once, then the limit runs from there.
fn losing(fine: &[Step], lost: u16, limit: u32, restart: u32) -> Script {
    let known = |code: u16| if lost == 0x1354 { code < 0x1354 || code == 0x137e } else { code != lost };
    let ends = |code: u16| [0x83d, 0x83c, DONE].contains(&code);
    let mut script = with_machine(fine.iter().filter(|step| match step {
        Step::Message(code, _) => known(*code),
        Step::Notice(code, _) => !ends(*code) && (lost != 0x1354 || *code < 0x83b),
        _ => true,
    }).cloned());
    script.extend([Step::Wait(limit - 1), Step::ReadRestart].map(sound));
    script.extend([(Step::Wait(1), vec![notice(FAILED, PICTURE)]), (Step::ReadRestart, vec![Effect::Restart(restart)])]);
    script.extend(after_the_fault(lost != 0x1354));
    script
}

/// The link's limits in ticks: exposure 10, taking 500, live view 151, file 1,600, free space 500, end 100.
fn scripts(fine: &[Step], recordings: &[Vec<Step>]) -> Vec<(String, Script)> {
    let mut all: Vec<(String, Script)> = Vec::new();
    for (index, steps) in recordings.iter().enumerate() {
        let mut twice = with_machine(steps.iter().cloned().chain([Step::Wait(100_000)]));
        twice.extend(twice.clone());
        twice.push(sound(Step::ReadRestart));
        all.push((format!("recording {index}, twice"), twice));
    }
    for (name, lost, limit, restart) in [("raw frame", 0x1354, 510, 1), ("sensor free", 0x135d, 151, 3), ("live view", 0x13a4, 151, 3), ("file", 0x136a, FILE_LIMIT, 2), ("free space", 0xac27, 500, 3), ("end", 0x9334, 100, 3)] {
        all.push((format!("without the {name}"), losing(fine, lost, limit, restart)));
    }
    let open = || vec![sound(press(PICTURE)), sound(Step::Machine(20, 2))];
    let gone = |script: &mut Script| script.extend([(Step::Wait(1), vec![notice(FAILED, PICTURE)]), (Step::ReadRestart, vec![Effect::Restart(1)])]);

    let event = |code: u16, number: u32| Step::Message(code, match code { 0x1354 => vec![0x1533668, 0, 0x1533140, 0, 0, number], 0x136c => vec![2, number, 0], 0xac27 => vec![0, u32::MAX], 0x13a4 => Vec::new(), _ => vec![number] });
    let events = |codes: &[u16]| codes.iter().map(|code| sound(event(*code, PICTURE))).collect::<Vec<_>>();
    for (last, restart, file) in [(0xac27, 3, 0x136a), (0xac27, 2, 0x136c)] {
        let mut late = open();
        late.extend(events(&[0x1354, 0x135d]));
        late.push(sound(Step::Wait(151)));
        late.extend(events(&[file]));
        late.push(sound(Step::Wait(100)));
        late.extend([(event(last, PICTURE), vec![notice(FAILED, PICTURE)]), (Step::ReadRestart, vec![Effect::Restart(restart)])]);
        late.extend(after_the_fault(true));
        all.push((format!("live view lost, then {file:x}"), late));
    }
    for (name, codes, limit, restart) in [
        ("failed write, no free space", &[0x1354, 0x135d, 0x13a4, 0x136c][..], 500, 2),
        ("failed write, no end", &[0x1354, 0x135d, 0x13a4, 0x136c, 0xac27], 100, 2),
        ("sensor free first, then no live view", &[0x135d, 0x1354], 151, 3),
        ("no live view, file closed", &[0x1354, 0x135d, 0x136a, 0xac27, 0x9334], 151, 3),
    ] {
        let mut script = open();
        script.extend(events(codes));
        let file_open = !codes.iter().any(|code| [0x136a, 0x136c].contains(code));
        // The file's own limit runs from the raw frame and is the later one.
        let limit = if file_open { FILE_LIMIT } else { limit };
        script.push(sound(Step::Wait(limit - 1)));
        script.extend([(Step::Wait(1), vec![notice(FAILED, PICTURE)]), (Step::ReadRestart, vec![Effect::Restart(if file_open { 2 } else { restart })])]);
        script.extend(after_the_fault(true));
        all.push((name.into(), script));
    }
    for (name, live_view_runs, parts) in [("no raw frame, silent parts", false, Parts::Silent), ("no file, silent parts", true, Parts::Silent), ("no file, silent lens", true, Parts::OnlyLiveViewAnswers), ("no raw frame, lens in motion", false, Parts::LensStaysInMotion)] {
        let mut script = open();
        // Two other requests are under way, and one of them ends in time.
        script.splice(2..2, [0x22c1, 0x23c1].map(|number| sound(Step::Notice(ACCEPTED, number))));
        script.push(sound(Step::Notice(DONE, 0x22c1)));
        let limit = if live_view_runs { script.extend(events(&[0x1354, 0x135d, 0x13a4])); FILE_LIMIT } else { 510 };
        script.extend([sound(Step::Wait(limit - 1)), (Step::Wait(1), vec![notice(FAILED, PICTURE), notice(DONE, 0x23c1)]), (Step::Notice(DONE, 0x23c1), Vec::new())]);
        script.extend(switch_off(live_view_runs, parts));
        all.push((name.into(), script));
    }
    let stock = |code, number| sound(Step::Notice(code, number));
    let mut requests: Script = [0x2001, 0x20c1, 0x2281, 0x23c1, 0x24c1].map(|number| stock(ACCEPTED, number)).to_vec();
    requests.extend([stock(SERIES_DONE, 0x20c1), stock(REFUSED, 0x2281), stock(FAILED, 0x23c1), stock(ACCEPTED, 0x23c2), stock(DONE, 0x24c1), stock(ACCEPTED, 0x816), stock(ACCEPTED, 0x2fc1)]);
    requests.extend(open());
    requests.extend([stock(ACCEPTED, PICTURE), stock(ACCEPTED, 0x22c1), stock(DONE, 0x22c2)]);
    requests.extend([sound(Step::Wait(509)), (Step::Wait(1), [vec![notice(FAILED, PICTURE)], [0x2001, 0x22c1, 0x23c2].map(|number| notice(DONE, number)).to_vec()].concat())]);
    all.push(("requests of many kinds under way".into(), requests));

    // Another task's notice changes nothing here: the picture is given up all the same, and only its own requests end.
    let mut foreign = open();
    foreign.extend([(ACCEPTED, 0x23c1), (DONE, PICTURE), (FAILED, PICTURE), (REFUSED, PICTURE)].map(|(code, number)| sound(Step::NoticeFrom(1, code, number))));
    foreign.push(sound(Step::Wait(509)));
    gone(&mut foreign);
    foreign.push(sound(Step::NoticeFrom(43, DONE, 0x2041)));
    all.push(("another task's notices".into(), foreign));

    let mut control = open();
    control.extend(events(&[0x1354, 0x135d, 0x13a4]));
    control.extend([sound(Step::Wait(FILE_LIMIT - 1)), (Step::Wait(1), vec![notice(FAILED, PICTURE)])]);
    let through_43 = switch_off(true, Parts::Answer);
    let silent = through_43.iter().position(|(step, _)| matches!(step, Step::Message(0x1395, _))).expect("task 43's last answer");
    control.extend(through_43[..silent].iter().cloned());
    control.extend([sound(Step::Wait(99)), (Step::Wait(1), through_43[silent].1.clone())]);
    all.push(("lens control silent to task 43".into(), control));

    for (word, sent) in [(1, 1), (2, 15)] {
        let mut short = open();
        short.push(sound(Step::Wait(509)));
        gone(&mut short);
        short.push(sound(Step::ShortLensEnd(word)));
        short.push((Step::Message(0x13e7, vec![2, 0, 0]), vec![Effect::Send(50, LENS_END, vec![LENS_CALLBACK, sent, 0, 0])]));
        all.push((format!("lens end with word {word}"), short));
    }

    let mut modes = Vec::new();
    for number in 0..=44 {
        modes.push(sound(Step::Mode(number)));
        let left_out = matches!(number, 5 | 6 | 8..=26 | 29..=32);
        for (code, key) in [(0x206, 0x87), (0x207, 0x87), (0x206, 0x9a)] {
            let step = Step::Message(code, vec![key, 0x9f, 0x81, 0x262, 0, 1, 0x2383]);
            modes.push(if left_out || code == 0x207 { (step, vec![notice(REFUSED, 0x2383)]) } else { sound(step) });
        }
        modes.push(sound(Step::Message(0x20a, vec![0, 0])));
    }
    modes.push(sound(Step::Mode(1)));
    for (words, several) in [([1, 0, 0x2000], false), ([1, 0, 0x400], true), ([0, 0, 0x400], false), ([1, 0, 0x6400], true), ([2, 0, 0x400], false)] {
        modes.push(sound(Step::Recognition(words)));
        modes.push(if several { (press(0x2383), vec![notice(REFUSED, 0x2383)]) } else { sound(press(0x2383)) });
        modes.push(sound(Step::Message(0x20a, vec![0, 0])));
    }
    modes.push(sound(Step::Recognition([0, 0, 0])));
    for state in 1..=18 {
        modes.push(sound(Step::Machine(20, state)));
        for (code, key) in [(0x207, 0x87), (0x206, 0x9a)] {
            let step = Step::Message(code, vec![key, 0x9f, 0x81, 0x262, 0, 1, 0x2383]);
            modes.push(if [11, 12, 15, 17].contains(&state) || code == 0x207 { (step, vec![notice(REFUSED, 0x2383)]) } else { sound(step) });
        }
    }
    all.push(("a press in every mode, and of every kind in every state".into(), modes));

    let busy = || (Step::ReadBusy, vec![Effect::Busy(1)]);
    let saved = |pictures| (Step::ReadSaved, vec![Effect::Saved(pictures)]);
    let unsaved = |pictures| (Step::ReadUnsaved, vec![Effect::Unsaved(pictures)]);
    let mut seen = vec![sound(Step::Wait(1)), sound(Step::ReadBusy), sound(Step::ReadUnsaved), saved(0)];
    seen.extend(open());
    seen.extend([sound(Step::Wait(1)), busy()]);
    for code in [0x1354, 0x135d] {
        seen.extend(events(&[code]));
        seen.push(busy());
    }
    for code in [0x13a4, 0x136a, 0x9334] {
        seen.push(unsaved(1));
        seen.extend(events(&[code]));
        seen.extend([Step::Wait(0), Step::ReadBusy].map(sound));
    }
    seen.push(saved(0));
    seen.extend(events(&[0xac27]));
    seen.extend([Step::Machine(20, 0), Step::Wait(1), Step::ReadBusy].map(sound));
    seen.push(sound(Step::ReadUnsaved));
    seen.push(saved(1));
    seen.extend(open());
    seen.push(sound(Step::Wait(509)));
    gone(&mut seen);
    seen.extend([sound(Step::ReadBusy), sound(Step::ReadUnsaved), saved(1)]);
    all.push(("the word for the interface".into(), seen));

    let mut early = open();
    early.extend(events(&[0x1354, 0x135d]));
    for state in 1..=18 {
        let begins_the_next = [11, 12, 15, 17].contains(&state);
        for (code, key) in [(0x207, 0x87), (0x206, 0x9a)] { early.push((Step::Message(code, vec![key, 0x9f, 0x81, 0x262, 0, 1, 0x2384]), vec![notice(REFUSED, 0x2384)])); }
        early.extend([sound(Step::Machine(20, state)), if begins_the_next { (press(0x2382), vec![notice(REFUSED, 0x2382)]) } else { sound(press(0x2382)) }]);
    }
    early.extend(events(&[0x13a4, 0x136a, 0xac27, 0x9334]));
    early.extend([Step::Machine(20, 0), press(0x2383)].map(sound));
    all.push(("a press in every state".into(), early));

    // Stock's order in overlapping shots, then the ends in another order, and as many at once as development holds.
    let begin = |number: u32| [press(number), Step::Machine(20, 2)].map(sound);
    let of = |number: u32, codes: &[u16]| codes.iter().map(|code| sound(event(*code, number))).collect::<Vec<_>>();
    let to_live_view = |number: u32| [begin(number).to_vec(), of(number, &[0x1354, 0x135d, 0x13a4]), vec![sound(Step::Machine(20, 11))]].concat();
    for state in [11, 12, 15] {
        let mut over = to_live_view(PICTURE);
        over.push(sound(Step::Machine(20, state)));
        over.extend(begin(0x2382));
        over.extend(of(PICTURE, &[0x136a]));
        over.push(sound(Step::ReadEnded));
        over.extend(of(PICTURE, &[0x9334]));
        over.extend([(Step::ReadEnded, vec![Effect::Ended(1)]), saved(1)]);
        over.extend(of(0x2382, &[0x1354, 0x135d, 0x13a4, 0x136a, 0xac27, 0x9334]));
        over.extend([Step::Machine(20, 0), Step::Wait(100_000), Step::ReadRestart, Step::ReadBusy, Step::ReadUnsaved].map(sound));
        over.push(saved(2));
        all.push((format!("a press in state {state} while the file is open"), over));
    }
    for swapped in [false, true] {
        let mut over = [to_live_view(PICTURE), to_live_view(0x2382)].concat();
        let ends = [of(PICTURE, if swapped { &[0x136a, 0xac27, 0x9334] } else { &[0x136a, 0x9334] }), of(0x2382, &[0x136a, 0xac27, 0x9334])];
        let [first, second] = ends;
        over.push(sound(Step::Wait(1_000)));
        over.extend(if swapped { [second, first].concat() } else { [first, second].concat() });
        over.extend([Step::Wait(100_000), Step::ReadRestart].map(sound));
        over.push(saved(2));
        all.push((format!("two files open, ends swapped: {swapped}"), over));
    }
    let mut full: Script = (0..12).flat_map(|index| to_live_view(PICTURE + index)).collect();
    full.push((press(0x238d), vec![notice(REFUSED, 0x238d)]));
    for index in 0..12 {
        full.push(sound(Step::Wait(FILE_LIMIT - 1)));
        full.extend(of(PICTURE + index, if index == 11 { &[0x136a, 0xac27, 0x9334] } else { &[0x136a, 0x9334] }));
    }
    full.extend([Step::Machine(20, 0), Step::Wait(100_000), Step::ReadRestart].map(sound));
    full.push(saved(12));
    all.push(("twelve pictures at once".into(), full));

    let mut by_stock = [to_live_view(PICTURE), to_live_view(0x2382)].concat();
    by_stock.extend([sound(Step::Notice(DONE, PICTURE)), (Step::ReadEnded, vec![Effect::Ended(1)]), sound(Step::Wait(FILE_LIMIT - 1))]);
    by_stock.push((Step::Wait(1), vec![notice(FAILED, 0x2382)]));
    all.push(("the earlier picture ended by stock".into(), by_stock));

    let mut memory = to_live_view(PICTURE);
    memory.extend(begin(0x2382));
    memory.extend(of(0x2382, &[0x1354, 0x135d]));
    memory.extend([sound(Step::Wait(FILE_LIMIT - 1)), (press(0x2383), vec![Effect::Handed(0, 0x206, vec![0x87, 0x9f, 0x81, 0x262, 0, 1, 0x2383])])]);
    memory.extend(of(PICTURE, &[0x136a, 0x9334]));
    memory.push(sound(Step::Wait(150)));
    memory.extend(of(0x2382, &[0x13a4, 0x136a, 0xac27, 0x9334]));
    memory.extend([Step::Machine(20, 0), Step::Wait(100_000), Step::ReadRestart].map(sound));
    memory.push(saved(2));
    all.push(("live view waits for memory".into(), memory));

    let mut silent: Script = [PICTURE, 0x2382].into_iter().flat_map(to_live_view).collect();
    silent.extend([sound(Step::Wait(FILE_LIMIT - 1)), (Step::Wait(1), vec![notice(FAILED, PICTURE), notice(FAILED, 0x2382)]), (Step::ReadRestart, vec![Effect::Restart(2)])]);
    silent.extend(after_the_fault(true));
    all.push(("no file of two closes".into(), silent));

    let mut shutter_later = to_live_view(PICTURE);
    shutter_later.extend(begin(0x2382));
    shutter_later.extend([Step::Wait(1_000), Step::Machine(20, 11)].map(sound));
    shutter_later.push((press(0x2383), vec![notice(REFUSED, 0x2383)]));
    shutter_later.extend(of(PICTURE, &[0x136a]));
    shutter_later.extend([(event(0x9334, PICTURE), vec![notice(FAILED, 0x2382)]), (Step::ReadRestart, vec![Effect::Restart(1)]), saved(1)]);
    all.push(("no raw frame while the file before it is open".into(), shutter_later));

    let both_lost = |restart| [(Step::Wait(1), vec![notice(FAILED, PICTURE), notice(FAILED, 0x2382)]), (Step::ReadRestart, vec![Effect::Restart(restart)])];
    let mut worse_later = to_live_view(PICTURE);
    worse_later.extend(begin(0x2382));
    worse_later.push(sound(Step::Wait(FILE_LIMIT - 1)));
    worse_later.extend(both_lost(1));
    worse_later.extend(after_the_fault(false));
    all.push(("no file, then no raw frame of the next".into(), worse_later));

    let mut stuck = to_live_view(PICTURE);
    stuck.push(sound(Step::Wait(FILE_LIMIT - 3)));
    stuck.extend(begin(0x2382));
    stuck.extend(of(0x2382, &[0x1354]));
    stuck.push(sound(Step::Wait(100)));
    stuck.extend(of(0x2382, &[0x135d]));
    stuck.push(sound(Step::Wait(100)));
    stuck.extend([(event(0x13a4, 0x2382), vec![notice(FAILED, PICTURE), notice(FAILED, 0x2382)]), (Step::ReadRestart, vec![Effect::Restart(2)])]);
    all.push(("the file's limit while the next picture is taken".into(), stuck));

    let mut reused = to_live_view(PICTURE);
    reused.extend(of(PICTURE, &[0x136a, 0xac27, 0x9334]));
    reused.extend(begin(0x2382));
    for code in [0x1354, 0x135d, 0x13a4] {
        reused.extend(of(0x2382, &[code]));
        reused.push(sound(Step::Wait(150)));
    }
    reused.extend(of(0x2382, &[0x136a, 0xac27, 0x9334]));
    reused.extend([Step::Machine(20, 0), Step::Wait(100_000), Step::ReadRestart].map(sound));
    reused.push(saved(2));
    all.push(("the next picture's sensor at its limit".into(), reused));

    let mut late = open();
    late.extend(events(&[0x1354]));
    late.push(sound(Step::Wait(150)));
    late.extend(events(&[0x135d]));
    late.extend([sound(Step::Wait(FILE_LIMIT - 151)), (Step::Wait(1), vec![notice(FAILED, PICTURE)]), (Step::ReadRestart, vec![Effect::Restart(2)])]);
    all.push(("live view's limit before the file's".into(), late));

    for codes in [[0x135d, 0x1354, 0x13a4, 0x136a, 0xac27, 0x9334], [0x1354, 0x136a, 0xac27, 0x135d, 0x13a4, 0x9334], [0x1354, 0x9334, 0x135d, 0x13a4, 0x136c, 0xac27], [0x1354, 0x135d, 0x136c, 0x9334, 0xac27, 0x13a4]] {
        let mut script = open();
        script.extend(codes.iter().flat_map(|code| [sound(Step::Wait(20)), sound(event(*code, PICTURE))]));
        script.extend([Step::Machine(20, 0), Step::Wait(100_000), Step::ReadRestart].map(sound));
        all.push((format!("sound in the order {codes:x?}"), script));
    }
    let mut other = open();
    other.extend([0x1354, 0x135d, 0x136a, 0x136c, 0x1368, 0x9334].map(|code| sound(event(code, 0x2399))));
    other.push(sound(Step::Wait(509)));
    gone(&mut other);
    all.push(("another picture's events".into(), other));

    let still_moving = [(0x206, 0x87), (0x207, 0x87), (0x206, 0x9a)].map(|(code, key)| (Step::Message(code, vec![key, 0x9f, 0x81, 0x262, 0, 1, 0x2383]), vec![notice(REFUSED, 0x2383)]));
    let mut word = vec![sound(Step::Shutter(1))];
    word.extend(still_moving);
    word.push(sound(Step::Shutter(0)));
    word.extend(open());
    all.push(("a press with the shutter's word set".into(), word));

    let mut shutter = open();
    shutter.extend([Step::Shutter(1), Step::Wait(2_000), Step::Shutter(0)].map(sound));
    gone(&mut shutter);
    all.push(("shutter's word set".into(), shutter));

    let mut focus = vec![sound(press(PICTURE)), sound(Step::Wait(100_000)), sound(Step::Machine(20, 2)), sound(Step::Wait(509))];
    gone(&mut focus);
    all.push(("held for focus".into(), focus));

    let mut names = Vec::new();
    for answer in [0, 2, 3] {
        names.extend([sound(Step::NextName(answer)), sound(Step::Message(0x204, vec![0x9f, 0x202, 1, 0x22c1])), (press(PICTURE), vec![notice(REFUSED, PICTURE)]), sound(Step::Message(0x20a, vec![0, 0]))]);
    }
    names.push(sound(Step::NextName(1)));
    names.extend(open());
    all.push(("no free name".into(), names));

    let half = || Step::Message(0x204, vec![0x9f, 0x202, 1, 0x22c1]);
    let release = || Step::Message(0x205, vec![0x2301, 0, 0]);
    let held = |step: Step| (step, Vec::new());
    let begun = || vec![sound(half()), sound(Step::Notice(ACCEPTED, 0x22c1)), held(press(PICTURE)), held(release())];
    let handed = |steps: &[Step]| steps.iter().map(|step| match step { Step::Message(code, payload) => Effect::Handed(0, *code, payload.clone()), _ => unreachable!() }).collect::<Vec<_>>();
    let mut through = begun();
    through.extend([Step::Wait(499), event(0x13a4, 0), Step::Notice(DONE, 0x22c1)].map(sound));
    through.extend([(Step::Wait(0), handed(&[press(PICTURE)])), (Step::Wait(0), handed(&[release()])), sound(half())]);
    all.push(("a press through waits for the half press".into(), through));
    let mut overdue = begun();
    overdue.extend([sound(Step::Wait(499)), (Step::Wait(1), [vec![notice(REFUSED, PICTURE)], handed(&[release()])].concat()), sound(Step::Notice(DONE, 0x22c1)), sound(press(0x2382))]);
    all.push(("the half press never ends".into(), overdue));
    let mut full_queue = begun();
    full_queue.push(held(Step::Message(0x205, vec![0x2302, 0, 0])));
    // The fourth message fills the queue, and the first two go on with it: the press as refused, the release to stock.
    full_queue.push((Step::Message(0x205, vec![0x2303, 0, 0]), [vec![notice(REFUSED, PICTURE)], handed(&[release()])].concat()));
    full_queue.extend([0x2302, 0x2303].map(|number| Step::Message(0x205, vec![number, 0, 0])).map(|step| (Step::Wait(0), handed(&[step]))));
    all.push(("more requests than are held".into(), full_queue));
    let mut lost_in_hold = open();
    lost_in_hold.extend(events(&[0x1354, 0x135d, 0x13a4]));
    lost_in_hold.extend([Step::Machine(20, 11), Step::Wait(FILE_LIMIT - 10), half(), Step::Notice(ACCEPTED, 0x22c1)].map(sound));
    lost_in_hold.extend([held(press(0x2382)), held(release()), sound(Step::Wait(9))]);
    lost_in_hold.push((Step::Wait(1), vec![notice(FAILED, PICTURE), notice(DONE, 0x22c1), notice(REFUSED, 0x2382), notice(ACCEPTED, 0x2301), notice(DONE, 0x2301)]));
    lost_in_hold.extend([(Step::ReadRestart, vec![Effect::Restart(2)]), sound(Step::Wait(100_000))]);
    lost_in_hold.extend(after_the_fault(true));
    all.push(("a picture lost while a press is held".into(), lost_in_hold));
    let mut answers = Vec::new();
    for word in [0, 2, 3, 4, 5, 0x0100, 0xffff_ff00] {
        answers.extend([sound(Step::NextShot(word)), sound(half()), (press(PICTURE), vec![notice(REFUSED, PICTURE)]), sound(Step::Message(0x20a, vec![0, 0]))]);
    }
    answers.extend([Step::NextShot(1), press(PICTURE)].map(sound));
    all.push(("shots that Root does not take".into(), answers));

    let decoder = vec![Step::LostDevices(0xff), half(), press(PICTURE), Step::ReadRestart];
    all.push(("the JPEG decoder lost".into(), decoder.into_iter().map(sound).collect()));
    let mut lost = vec![sound(half()), sound(Step::LostDevices(0x100)), sound(half()), (Step::ReadRestart, vec![Effect::Restart(4)])];
    for word in [0x100, 0x1_0000, 0x100_0000] {
        lost.push(sound(Step::LostDevices(word)));
        for (code, key) in [(0x206, 0x87), (0x206, 0x9a), (0x207, 0x87)] { lost.push((Step::Message(code, vec![key, 0x9f, 0x81, 0x262, 0, 1, 0x2383]), vec![notice(REFUSED, 0x2383)])); }
        lost.push((Step::ReadRestart, vec![Effect::Restart(4)]));
        lost.extend([Step::Message(0x20a, vec![0, 0]), half(), Step::Message(0x206, vec![0x40, 0, 0, 0, 0, 0, 0x2384]), Step::Message(0x201, vec![0xe6, 0x81, 0x22b, 0x81, 0x2041]), Step::Message(0x13e7, vec![1, 0, 0])].map(sound));
    }
    all.push(("a device lost".into(), lost));

    let mut during = open();
    during.push(sound(Step::LostDevices(0x100)));
    during.extend(events(&[0x1354, 0x135d]));
    during.push(sound(press(0x2382)));
    during.extend(events(&[0x13a4, 0x136a, 0xac27, 0x9334]));
    during.extend([Step::Machine(20, 0), Step::ReadRestart].map(sound));
    during.extend([(press(0x2383), vec![notice(REFUSED, 0x2383)]), (Step::ReadRestart, vec![Effect::Restart(4)])]);
    all.push(("a device lost during a picture".into(), during));

    let withdrawn = |step: Step| [press(PICTURE), step, Step::Machine(20, 2), Step::Wait(100_000)].map(sound).to_vec();
    all.push(("refused by stock".into(), withdrawn(Step::Notice(REFUSED, PICTURE))));
    all.push(("released before the start".into(), withdrawn(Step::Message(0x20a, vec![0, 0]))));

    let mut ended = open();
    ended.extend([Step::Wait(100), Step::Notice(DONE, 0x2041), Step::Notice(DONE, PICTURE), Step::Machine(20, 0), Step::Wait(100_000)].map(sound));
    all.push(("ended by stock".into(), ended));

    let states = [Step::Machine(21, 3), press(PICTURE), Step::Message(0x20a, vec![0, 0]), Step::Machine(21, 9), Step::Machine(77, 1), press(PICTURE)];
    all.push(("states no run has shown".into(), states.map(sound).to_vec()));

    let plain = [Step::Status(-5i32 as u32), Step::Message(0x13ff, (0..40).collect()), Step::Message(0x206, vec![0x87]), Step::Wait(100_000)];
    all.push(("nothing for the unit".into(), plain.map(sound).to_vec()));
    all
}

#[derive(Default, Serialize)]
struct Report { link: String, scripts: usize, steps: usize, failures: Vec<String>, instructions: usize, stack: u32, words: usize, executed: usize, faults: usize, missed: Vec<Mutation>, passed: bool }

fn report() -> Result<bool> {
    let arguments: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [link, fine, output, others @ ..] = arguments.as_slice() else { return Err(USAGE.into()) };
    let text = |path: &PathBuf| recorded(&String::from_utf8(read(path)?).map_err(|error| error.to_string())?);
    let (link, fine) = (read(link)?, text(fine)?);
    let recordings = [Ok(fine.clone())].into_iter().chain(others.iter().map(text)).collect::<Result<Vec<_>>>()?;
    let linked = sections(&link, &EXTENTS)?;
    let mut report = Report { link: sha256(&link), ..Report::default() };
    // The second start lets every limit cross the tick's wrap.
    let all: Vec<(u32, String, Script)> = [1_000, 0xffff_ffc0].into_iter().flat_map(|tick| scripts(&fine, &recordings).into_iter().map(move |(name, script)| (tick, name, script))).collect();
    let mut guest = Guest::open(&linked, None)?;
    let mut reference = Vec::new();
    for (tick, name, script) in &all {
        report.scripts += 1;
        report.steps += script.len();
        match guest.run(*tick, script) {
            Err(error) => report.failures.push(format!("{name} at {tick:#x}: {error}")),
            Ok(seen) => {
                if let Some(at) = (0..script.len()).find(|at| seen[*at].effects != script[*at].1) {
                    report.failures.push(format!("{name} at {tick:#x}, step {at}, {:x?}: {:x?}, expected {:x?}", script[at].0, seen[at].effects, script[at].1));
                }
                reference.push(seen);
            }
        }
    }
    let state = guest.state.get_mut();
    (report.instructions, report.stack) = (state.instructions, STACK - state.lowest);
    let executed = std::mem::take(&mut state.executed);
    report.words = linked.iter().filter(|(address, _)| *address != guest.data.0 && *address != RESTART && !(TABLE.0..TABLE.1).contains(address)).map(|(_, bytes)| bytes.len() / 4).sum();
    report.executed = executed.len();
    report.passed = report.failures.is_empty();
    if report.passed {
        let faults: Vec<Mutation> = linked.iter().flat_map(|(base, bytes)| bytes.chunks_exact(4).zip((*base..).step_by(4))).filter(|(_, address)| executed.contains(address))
            .filter_map(|(word, address)| fault(u32::from_le_bytes(word.try_into().unwrap())).map(|word| Mutation { address, word })).collect();
        report.faults = faults.len();
        let survivors = on_threads(faults.len(), |index| -> Result<bool> {
            let mut guest = Guest::open(&linked, Some(faults[index]))?;
            Ok(all.iter().zip(&reference).all(|((tick, _, script), reference)| guest.run(*tick, script).as_ref() == Ok(reference)))
        });
        for (fault, survives) in faults.iter().zip(survivors) { if survives? { report.missed.push(*fault); } }
    }
    write(output, &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(report.passed)
}
fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("picture-watch-replay: {error}"); ExitCode::from(2) }
    }
}
