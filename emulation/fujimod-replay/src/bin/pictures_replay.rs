//! Asks stock and `//replacement/develop:pictures-image` the same questions about drawn pictures: every answer and every word of
//! the pictures' memory must be stock's. The report lists stock's instructions no question reached. `faults` breaks one word at a time
//! of the owned link.
use fujimod_emulator_cpu::{Cpu, Hook, HookRange, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, replay::{UNDEFINED, fault, get, on_threads, put, sections, set, words}};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "pictures-replay IMAGE4 IMAGE5 LINK_ELF STATES OUTPUT_JSON [faults]";
const IMAGE4: u32 = 0x61c400;
const IMAGE5: u32 = 0xbf1a00;
const RAM_BYTES: usize = 0x2000000;
const END: u32 = 0x60000000;
const STACK: u32 = 0x60020000;
const RETURN: u32 = 0xe12fff1e;
/// Where stock reports a picture that is not there. It does not come back from it in a state worth comparing.
const REPORT: u32 = 0xe87944;
const LINKED: (u32, u32) = (0xaca420, 0xae0000);

/// Of one picture alone.
const OF_PICTURE: [(u32, u32); 28] = [(0xe6e138, 112), (0xe73a74, 76), (0xe73ac0, 24), (0xe73b18, 48), (0xe73b48, 48), (0xe7483c, 112), (0xe748ac, 28), (0xe748c8, 140), (0xe74954, 56), (0xe74a84, 148), (0xe74b18, 252), (0xe74c14, 84), (0xe74c68, 96), (0xe74d40, 112), (0xe74db0, 372), (0xe75490, 100), (0xe7555c, 116), (0xe75ab0, 176), (0xe75b60, 152), (0xe7a2dc, 52), (0xe7a310, 68), (0xe7b5c4, 88), (0xe7bc48, 304), (0xe7c868, 36), (0xe7c88c, 136), (0xe7cbd0, 284), (0xe7ccec, 148), (0xe7cd80, 284)];
const ALL_REACHED: u32 = 0xe74cc8;
const COMPOSITION_ALLOWS: u32 = 0xe7ce9c;
const COUNT: u32 = 0xe87114;
const NUMBERED: u32 = 0xe88804;
const BEFORE: u32 = 0xe886ec;
const AFTER: u32 = 0xe885b8;
const NO_SERIES: u32 = 0xe754f4;
const CURRENT_KIND: u32 = 0xe79968;
const OTHERS: [(u32, u32); 8] = [(0xe74cc8, 120), (0xe754f4, 104), (0xe79968, 52), (0xe7ce9c, 2132), (0xe87114, 176), (0xe885b8, 308), (0xe886ec, 280), (0xe88804, 156)];
/// What the frame module does with a picture.
const ACTIONS: [(u32, u32); 10] = [(0xe7ad80, 2116), (0xe6f280, 460), (0xe6f44c, 460), (0xe76fb8, 432), (0xe77d4c, 560), (0xe79608, 432), (0xe797b8, 432), (0xe7a3ec, 384), (0xe7a9e0, 928), (0xe79da8, 188)];
/// Code of stock that only actions reach, beside the pools and the notices' trace.
const ACTIONS_HELPERS: [(u32, u32); 7] = [(0xe79e64, 432), (0xe7a018, 224), (0xe73d70, 176), (0xe79c0c, 408), (0xe7a56c, 532), (0xe87394, 92), (0xe88324, 204)];
const CLASS: u32 = 0xe75490;
const EXPOSURE_NOTICES: [u32; 2] = [0xe6f280, 0xe6f44c];
const ENDED_NOTICE: u32 = 0xe77d4c;
const HAS_ROOM: u32 = 0xe7a3ec;
const TAKE_FRAME: u32 = 0xe7a9e0;
const TAKE_STILL_BUFFER: u32 = 0xe79da8;
const REQUEST: u32 = 0xe7ad80;
const LISTENER: u32 = 0x6000_1000;
/// What the exposure's request calls, by how many arguments each takes and what it answers.
const EXPOSURE_SERVICES: [(u32, usize, Answers); 17] = [
    (0xe52950, 5, Answers::Nothing), (0xeb2eb8, 1, Answers::Block), (0x7378cc, 1, Answers::Nothing), (0xe76504, 1, Answers::Nothing), (0xeb3464, 1, Answers::Block),
    (0x75db54, 2, Answers::Nothing), (0x75dbb4, 2, Answers::Nothing), (0x75db84, 2, Answers::Nothing), (0xeb2bb0, 1, Answers::Word), (0xe884c4, 1, Answers::Word), (0xe883f0, 2, Answers::Block),
    (0xeb2b5c, 1, Answers::Word), (0xeb2fd8, 1, Answers::Word), (0xeb30f8, 1, Answers::Word), (0xeb3218, 1, Answers::Word), (0xeb3338, 1, Answers::Word), (0xef9064, 15, Answers::Nothing),
];
#[derive(Clone, Copy)]
enum Answers { Nothing, Word, Block }
const BLOCKS: u32 = 0x1c8_0000;
const SETTINGS_WORDS: u32 = 0x1595b70;
const SMALL_IMAGE: u32 = 0x1596718;
const LEVELS_OF: u32 = 0x15adb54;
const DARK_FRAME_RUNS: u32 = 0x15ad540;
const SMALL_IMAGE_PLACE: u32 = 0x1583e78;
const FIXED_PATTERN_OFF: u32 = 0x1594c54;
/// The words that an action writes for its caller.
const RESULTS: u32 = 0x6000_2000;

/// The pools of buffers: how many are free, how many there are, the next free one, one by its number, the one a picture has;
/// then what changes them.
const POOL_FREE: u32 = 0xe47188;
const POOL_SIZE: u32 = 0xe44e98;
const POOL_NEXT: u32 = 0xe47070;
const POOL_AT: u32 = 0xe44e1c;
const POOL_OWNED: u32 = 0xe44dbc;
const POOL_TAKE: u32 = 0xe6da74;
const POOL_KEEP: u32 = 0xe46b68;
const POOL_GIVE_BACK: u32 = 0xe46090;
/// Without an effect here: a missing listener, the current task and a text for a developer, and the critical pair.
const NOTES: [u32; 5] = [0xeb0498, 0xe86d30, 0x726658, 0x7235d8, 0x7236b0];
/// Stock keeps one more frame than it has places for, on its stack.
const OVERFLOW: u32 = 0xe7ab20;
const SERVICES: [u32; 9] = [LISTENER, POOL_FREE, POOL_SIZE, POOL_NEXT, POOL_AT, POOL_OWNED, POOL_TAKE, POOL_KEEP, POOL_GIVE_BACK];
const POOLS: u32 = 0x1c0_0000;
const POOL_BYTES: u32 = 0x1000;
const ENTRY_BYTES: u32 = 0x1c;
/// Frames that a series shares.
const SHARED: u32 = 0x157_d484;

/// Stock's list of awaited events, which ours does not keep.
const EVENT_LIST: (u32, u32) = (0x15aff70, 0x15b0000);

const PLACES: u32 = 0x157be10;
const FLAGS: u32 = 0x157dd34;
const STATE_BASE: u32 = 0x157dd3c;
const WANTED: u32 = 0x1581f60;
const BEGUN: u32 = 0x15967c4;
const ENDS_WITH_LEFT: u32 = 0x15967b7;
const SESSION: u32 = 0x157dc08;
const RECORDS: u32 = 0x15965f0;
const RECORD_BYTES: u32 = 464;
const STATES: u32 = 0x1800000;
const STATE_BYTES: u32 = 0x326c;
const PLANS: u32 = 0x1a00000;
const CONFIGURATION: u32 = 0x1b00000;
const PICTURES: u32 = 6;
/// What a run may write and what is compared: the records and the pictures' states.
const COMPARED: [(u32, usize); 11] = [(SETTINGS_WORDS, 0x20), (SMALL_IMAGE, 0x30), (LEVELS_OF, 0x24), (DARK_FRAME_RUNS, 4), (SMALL_IMAGE_PLACE, 4), (BLOCKS, 0x400), (RECORDS, 0x1000), (STATES, (STATE_BYTES * PICTURES) as usize), (SHARED, 0x680), (WANTED, 0x10), (RESULTS, 8)];

struct Dice(u64);
impl Dice {
    fn word(&mut self) -> u32 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; (self.0 >> 16) as u32 }
    fn below(&mut self, limit: u32) -> u32 { self.word() % limit }
    fn once(&mut self) -> bool { self.below(2) == 0 }
    fn of<T: Copy>(&mut self, values: &[T]) -> T { values[self.below(values.len() as u32) as usize] }
    /// Members with one density of the drawn few.
    fn members(&mut self) -> u32 { match self.below(4) { 0 => self.word() & self.word(), 1 => self.word() | self.word(), 2 => u32::MAX, _ => self.word() } }
}

#[derive(Clone, Copy, Default)]
struct Pools { seed: u32, size: u32, free: u32 }
/// A service that was called, and with what.
type Effect = (u32, Vec<u32>);
struct State { executed: BTreeSet<u32>, reported: bool, failure: Option<String>, pools: Pools, asked: [u32; 2], listener_arguments: usize, effects: Vec<Effect> }
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State> }
/// The CPU drops first: its hooks and mappings point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, _context: Box<Context>, _ram: Backing }

unsafe fn parts<'a>(data: *mut c_void) -> (&'a dyn Cpu, &'a mut State) {
    let context = unsafe { &*data.cast::<Context>() };
    unsafe { (&*context.cpu, &mut *(*context.state).get()) }
}
unsafe fn stop(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    state.reported |= address as u32 != END;
    if let Err(error) = cpu.stop() { state.failure.get_or_insert(error); }
}
impl Pools {
    fn mixed(self, values: &[u32]) -> u32 { values.iter().fold(self.seed, |mixed, value| (mixed ^ value).wrapping_mul(0x9e37_79b1).rotate_left(13)) }
    fn free(self, pool: u32) -> u32 { self.free >> (pool % 3 * 4) & 0xf }
    fn at(self, pool: u32, index: u32) -> u32 { POOLS + pool * POOL_BYTES + index * ENTRY_BYTES }
}
fn serve(cpu: &dyn Cpu, state: &mut State, address: u32) -> Result<()> {
    let [a, b, c, d] = [0, 1, 2, 3].map(|register| get(cpu, arm::CORE[register]));
    let (a, b, c, d) = (a?, b?, c?, d?);
    let pools = state.pools;
    let answer = match address {
        LISTENER => {
            let stack = get(cpu, arm::CORE[13])?;
            let mut given = vec![a, b, c, d];
            given.extend(words(cpu, stack, 4 * 11)?);
            given.truncate(state.listener_arguments);
            state.effects.push((address, given));
            0
        }
        POOL_FREE => pools.free(a),
        POOL_SIZE => pools.size,
        POOL_NEXT => { state.asked[0] += 1; pools.at(a, pools.mixed(&[state.asked[0]]) % pools.size) }
        POOL_AT => pools.at(a, b),
        POOL_OWNED => pools.at(b, pools.mixed(&[a, b, c]) % pools.size),
        POOL_TAKE => { state.effects.push((address, vec![a, b, c, d])); 0 }
        POOL_KEEP => {
            state.asked[1] += 1;
            let kept = [a, state.asked[1], pools.at(a, state.asked[1])];
            put(cpu, b, &kept)?;
            state.effects.push((address, vec![a]));
            0
        }
        POOL_GIVE_BACK => { state.effects.push((address, words(cpu, a, 12)?)); 0 }
        _ => match EXPOSURE_SERVICES.iter().find(|service| service.0 == address) {
            Some(&(_, count, answers)) => {
                let mut given = vec![a, b, c, d];
                if count > 4 { given.extend(words(cpu, get(cpu, arm::CORE[13])?, 4 * (count - 4))?); }
                given.truncate(count);
                let mixed = pools.mixed(&given).wrapping_add(address);
                state.effects.push((address, given));
                match answers { Answers::Nothing => 0, Answers::Word => mixed, Answers::Block => BLOCKS + mixed % 0xe0 * 4 }
            }
            None => 0,
        },
    };
    set(cpu, arm::CORE[0], answer)
}
unsafe fn service(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    if let Err(error) = serve(cpu, state, address as u32) { state.failure.get_or_insert(error); let _ = cpu.stop(); }
}
unsafe fn trace(address: u64, _: u32, data: *mut c_void) { unsafe { parts(data) }.1.executed.insert(address as u32); }

type Link = [(u32, Vec<u8>)];
#[derive(Clone, Copy, Serialize)]
struct Mutation { address: u32, word: u32 }

/// An answer, or `None` when the code reports that there is none or reads where no memory is.
type Answer = Option<u32>;

impl Guest {
    fn open(images: [&[u8]; 2], link: Option<&Link>, mutation: Option<Mutation>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        unsafe { cpu.map_backing(0, RAM_BYTES, 7, NonNull::new(ram.as_ptr()).ok_or("null RAM")?)? };
        cpu.map_zeroed(u64::from(END), 0x30000, 7)?;
        let state = Box::new(UnsafeCell::new(State { executed: BTreeSet::new(), reported: false, failure: None, pools: Pools::default(), asked: [0; 2], listener_arguments: 0, effects: Vec::new() }));
        let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
        let data = (&raw mut *context).cast();
        cpu.write_memory(u64::from(IMAGE4), images[0])?;
        cpu.write_memory(u64::from(IMAGE5), images[1])?;
        let traced = if let Some(link) = link {
            for (start, bytes) in extents() { put(&*cpu, start, &vec![UNDEFINED; (bytes / 4) as usize])?; }
            for (address, bytes) in link { cpu.write_memory(u64::from(*address), bytes)?; }
            vec![(LINKED.0, LINKED.1 - LINKED.0)]
        } else { extents().collect() };
        unsafe {
            for at in [REPORT, OVERFLOW, END].map(u64::from) { cpu.install_hook(Hook::Instruction { callback: stop, data, range: HookRange::Inclusive { begin: at, end: at } })?; }
            for (start, bytes) in traced { cpu.install_hook(Hook::Instruction { callback: trace, data, range: HookRange::Inclusive { begin: u64::from(start), end: u64::from(start + bytes - 1) } })?; }
        }
        for at in SERVICES.into_iter().chain(NOTES).chain(EXPOSURE_SERVICES.map(|service| service.0)).map(u64::from) { unsafe { cpu.install_hook(Hook::Instruction { callback: service, data, range: HookRange::Inclusive { begin: at, end: at } })? }; }
        for at in SERVICES.into_iter().chain(NOTES).chain(EXPOSURE_SERVICES.map(|service| service.0)).chain([END]) { put(&*cpu, at, &[RETURN])?; }
        if let Some(Mutation { address, word }) = mutation { put(&*cpu, address, &[word])?; }
        Ok(Self { cpu, state, _context: context, _ram: ram })
    }
    fn ask(&mut self, entry: u32, arguments: &[u32]) -> Result<Answer> {
        let cpu = &*self.cpu;
        self.state.get_mut().reported = false;
        set(cpu, arm::CPSR, 0x13)?;
        for (register, value) in arm::CORE.iter().zip(arguments.iter().copied().chain([0x11111111, 0x22222222, 0x33333333])).take(4) { set(cpu, *register, value)?; }
        put(cpu, STACK, arguments.get(4..).unwrap_or_default())?;
        set(cpu, arm::CORE[13], STACK)?;
        set(cpu, arm::CORE[14], END)?;
        let run = cpu.run(Run { begin: u64::from(entry), until: Some(u64::from(END)), watchdog_us: 0, instructions: Some(3_000_000) });
        let state = self.state.get_mut();
        if let Some(failure) = state.failure.take() { return Err(failure); }
        if state.reported || run.is_err() { return Ok(None); }
        let at = get(cpu, arm::CORE[15])?;
        if at != END { return Ok(None); }
        get(cpu, arm::CORE[0]).map(Some)
    }
    fn compared(&self) -> Result<Vec<Vec<u8>>> {
        COMPARED.iter().map(|&(address, bytes)| { let mut held = vec![0; bytes]; self.cpu.read_memory(u64::from(address), &mut held)?; Ok(held) }).collect()
    }
}

/// Stock's code that the link replaces.
fn replaced() -> impl Iterator<Item = (u32, u32)> { OF_PICTURE.into_iter().chain(OTHERS).chain(ACTIONS) }
fn extents() -> impl Iterator<Item = (u32, u32)> { replaced().chain(ACTIONS_HELPERS) }

struct Drawn { memory: Vec<(u32, Vec<u32>)>, questions: Vec<(u32, Vec<u32>)>, actions: Vec<(u32, Vec<u32>)>, pools: Pools }

/// Up to six pictures in up to three series, with everything a question reads. A series may lack a base, and a picture a frame.
fn draw(seed: u64) -> Drawn {
    let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut order: Vec<u32> = (0..PICTURES).collect();
    for at in (1..order.len()).rev() { order.swap(at, dice.below(at as u32 + 1) as usize); }
    let amount = 1 + dice.below(PICTURES) as usize;
    let mut places = vec![u32::MAX; 402];
    let series_kinds = 1 + dice.below(3);
    let mut memory = Vec::new();
    let mut states = vec![0u32; (STATE_BYTES * PICTURES / 4) as usize];
    let plain = dice.below(3) == 0;
    let size = dice.of(&[8, 8, 8, 5, 6, 7]);
    let composed = dice.below(3) == 0;
    for (at, &picture) in order.iter().enumerate() {
        if at < amount { places[2 * at] = picture; places[2 * at + 1] = dice.of(&[1, 1, 1, 1, 2, 0]); }
        let mut field = |offset: u32, value: u32| states[((picture * STATE_BYTES + offset) / 4) as usize] = value;
        let drive = if plain { 0 } else { dice.below(9) };
        for (offset, value) in [
            (0x4a8, drive), (0x4ac, dice.of(&[0, 0, 1, 2])), (0x4b4, if composed { dice.of(&[0x19, 0x1a]) } else { dice.of(&[0, 1, 0xf, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x20, 0x2c]) }),
            (0x4e8, dice.below(5)), (0x5a0, dice.of(&[1, 1, 0, 2])), (0x5c4, dice.of(&[1, 1, 0])), (0x640, dice.below(3)), (0x710, dice.word()),
            (0x1680, dice.below(3) | dice.below(3) << 16), (0x27ac, dice.of(&[0, 0, 1, 2])), (0x2fa0, 40 + dice.below(series_kinds)), (0x2fb8, dice.below(2)),
            (0x3098, PLANS + 0x60 * dice.below(4)),
            (0x78, u32::from(size != 8)), (0x550, dice.of(&[0, 0x96, 0x97, 0x98, 0x99])), (0x5a8, dice.of(&[0, 0, 0, 1, 2])), (0x614, dice.of(&[0, 0, 0, 1])), (0x61c, dice.of(&[0, 0, 0, 1])),
            (0x6c0, dice.word()), (0x63c, dice.below(3)), (0x27a8, dice.below(2)),
        ] { field(offset, value); }
    }
    memory.push((PLACES, places.clone()));
    memory.push((STATES, states));
    let mut records = vec![0u32; 0x400];
    for picture in 0..PICTURES {
        let mut put = |offset: u32, value: u32| records[((picture * RECORD_BYTES + offset) / 4) as usize] = value;
        for word in 0..2 { put(0x304 + 4 * word, dice.members()); }
        for word in 0..7 { put(0x30c + 4 * word, dice.members()); put(0x328 + 4 * word, dice.members()); }
        for (offset, value) in [(0x38c, dice.of(&[0x81, 0x81, 0x96, 0x97, 0x98])), (0x390, dice.below(2)), (0x39c, dice.below(11))] { put(offset, value); }
        for (offset, value) in [(0x1f0, dice.word()), (0x204, dice.of(&[LISTENER, LISTENER, LISTENER, 0])), (0x20c, dice.word()), (0x210, dice.word()), (0x214, dice.word()), (0x21c, dice.word()), (0x380, dice.word())] { put(offset, value); }
    }
    let exposures = 1 + dice.below(4);
    records[((BEGUN - RECORDS) / 4) as usize] = exposures;
    records[((ENDS_WITH_LEFT - RECORDS) / 4) as usize] = dice.below(3) << (8 * (ENDS_WITH_LEFT % 4));
    memory.push((RECORDS, records));
    let flag = |dice: &mut Dice| dice.of(&[0u32, 0, 0, 0, 1, 2]);
    memory.push((FLAGS, vec![flag(&mut dice) | flag(&mut dice) << 8]));
    memory.push((STATE_BASE, vec![STATES]));
    memory.push((WANTED, vec![dice.of(&[exposures, exposures, 1, 2, 3]), dice.below(3), dice.word(), dice.below(3)]));
    memory.push((SESSION, vec![dice.of(&[0, 0, 0, 1])]));
    let mut shared = vec![0; 0x1a0];
    let taken = dice.below(12) as usize;
    for place in 0..taken { let at = 13 * place; shared[at] = if dice.once() { 40 + dice.below(series_kinds) } else { 90 }; shared[at + 1] = dice.of(&[20, 43]); shared[at + 2] = dice.of(&[10, 12, 1]); shared[at + 5] = dice.word(); }
    memory.push((SHARED, shared));
    memory.push((RESULTS, vec![0x5a5a_5a5a; 2]));
    memory.push((BLOCKS, (0..0x100).map(|_| dice.word()).collect()));
    memory.push((SETTINGS_WORDS, vec![0x5a5a_5a5a; 8]));
    memory.push((SMALL_IMAGE, vec![0x5a5a_5a5a; 12]));
    memory.push((LEVELS_OF, (0..9).map(|at| if at < 3 && dice.once() { 0 } else { dice.word() }).collect()));
    memory.push((DARK_FRAME_RUNS, vec![0x5a5a_5a5a]));
    memory.push((SMALL_IMAGE_PLACE, vec![0x5a5a_5a5a]));
    memory.push((FIXED_PATTERN_OFF, vec![dice.below(3)]));
    memory.push((PLANS, (0..0x60).map(|at| if at % 24 == 22 { dice.below(3) } else { 0 }).collect()));
    memory.push((0x96ca50, vec![CONFIGURATION]));
    memory.push((CONFIGURATION + 0x80, vec![dice.of(&[0, 0xa5, 0xa9, 0xa9])]));
    memory.push((CONFIGURATION + 0xa440, vec![dice.below(5)]));
    memory.push((0x9134f8, vec![dice.of(&[0, 0, 1])]));

    let mut questions = Vec::new();
    for at in 0..amount as u32 {
        let picture = places[2 * at as usize];
        questions.extend(OF_PICTURE.iter().map(|&(entry, _)| (entry, vec![picture])));
        questions.push((ALL_REACHED, vec![picture, dice.below(217)]));
        questions.extend([2, 4, 34, 42, 50, 78, 80, 82, 84, 88, 98, 100, 102, 6, 0].map(|event| (COMPOSITION_ALLOWS, vec![event, picture])));
        for kind in 0..3 {
            questions.push((BEFORE, vec![picture, dice.below(4), kind]));
            questions.push((AFTER, vec![picture, dice.below(4), kind]));
            questions.push((NUMBERED, vec![dice.below(6), kind]));
        }
    }
    questions.extend([0, 1, 2].map(|kind| (COUNT, vec![kind])));
    questions.push((NO_SERIES, vec![]));
    questions.push((CURRENT_KIND, vec![]));
    questions.push((NUMBERED, vec![dice.of(&[201, 250]), dice.below(3)]));
    let addresses: Vec<u32> = (0..64).map(|at| 0x4000_0000 + 0x10_0000 * at + 0x1000 * dice.below(4)).collect();
    for pool in [20, 22, 43] {
        memory.push((POOLS + pool * POOL_BYTES, (0..16).flat_map(|at| { let mut entry = [0; 7]; entry[1] = addresses[at]; entry }).collect()));
    }
    let mut actions = Vec::new();
    for at in 0..amount as u32 {
        let picture = places[2 * at as usize];
        for (entry, _) in ACTIONS {
            match entry {
                // Called with the picture's own class, which the run asks for.
                TAKE_FRAME => for shutter in 0..2 { actions.push((entry, vec![picture, 0, shutter, RESULTS, RESULTS + 4])); },
                REQUEST => for shutter in 0..2 { let class = dice.of(&[0, 1, 2, 3, 4]); actions.push((entry, vec![picture, shutter, class])); },
                TAKE_STILL_BUFFER => for shutter in 0..2 { actions.push((entry, vec![picture, 0, shutter, RESULTS])); },
                _ => actions.push((entry, vec![picture])),
            }
        }
    }
    let pools = Pools { seed: dice.word(), size, free: [0; 3].iter().fold(0, |all, _| all << 4 | dice.of(&[0, 1, 2, size, size])) };
    Drawn { memory, questions, actions, pools }
}

fn act(guest: &mut Guest, drawn: &Drawn, entry: u32, arguments: &[u32]) -> Result<Done> {
    for (address, words) in &drawn.memory { put(&*guest.cpu, *address, words)?; }
    let Some(class) = guest.ask(CLASS, &arguments[..1])? else { return Ok(None) };
    let flags = words(&*guest.cpu, FLAGS, 4)?[0];
    let state = guest.state.get_mut();
    state.pools = drawn.pools;
    state.asked = [0; 2];
    state.effects.clear();
    state.listener_arguments = match (entry, class) {
        _ if EXPOSURE_NOTICES.contains(&entry) && flags & 0xff == 1 => 5,
        _ if EXPOSURE_NOTICES.contains(&entry) && flags >> 8 & 0xff == 1 => 3,
        _ if EXPOSURE_NOTICES.contains(&entry) => 15,
        (REQUEST, _) => match arguments[2] { 1 | 2 => 14, 3 => 8, _ => 15 },
        (_, 1) => 14,
        (ENDED_NOTICE, 3) => 8,
        _ => 15,
    };
    let mut arguments = arguments.to_vec();
    if matches!(entry, TAKE_FRAME | TAKE_STILL_BUFFER) { arguments[1] = class; }
    // It finds the picture itself.
    if entry == REQUEST { arguments = vec![arguments[2], arguments[1]]; }
    let Some(answer) = guest.ask(entry, &arguments)? else { return Ok(None) };
    Ok(Some((std::mem::take(&mut guest.state.get_mut().effects), if entry == HAS_ROOM { answer } else { 0 }, guest.compared()?)))
}

/// Each answer; the memory after each state's questions.
type Seen = (Vec<Answer>, Vec<Vec<u8>>, Vec<Done>);
/// The services called, the answer of the one action that has one, and the memory after it.
type Done = Option<(Vec<Effect>, u32, Vec<Vec<u8>>)>;
fn answers(guest: &mut Guest, drawn: &Drawn) -> Result<Seen> {
    for (address, words) in &drawn.memory { put(&*guest.cpu, *address, words)?; }
    put(&*guest.cpu, EVENT_LIST.0, &[0; 0x24])?;
    let given = drawn.questions.iter().map(|(entry, arguments)| guest.ask(*entry, arguments)).collect::<Result<_>>()?;
    let after = guest.compared()?;
    let done = drawn.actions.iter().map(|(entry, arguments)| act(guest, drawn, *entry, arguments)).collect::<Result<_>>()?;
    Ok((given, after, done))
}

#[derive(Serialize)]
struct Difference { state: u64, question: String, stock: Answer, owned: Answer }
#[derive(Serialize)]
struct Report { link: String, states: u64, answers: usize, without_picture: BTreeMap<u32, usize>, different: Vec<Difference>, never_reached: BTreeMap<u32, Vec<u32>>, owned_never_reached: Vec<u32>, faults: Option<Faults> }
#[derive(Serialize)]
struct Faults { broken: usize, unnoticed: Vec<Mutation> }

fn compare(state: u64, drawn: &Drawn, stock: &Seen, owned: &Seen) -> Vec<Difference> {
    let mut found: Vec<_> = drawn.questions.iter().zip(stock.0.iter().zip(&owned.0)).filter(|(_, (stock, owned))| stock.is_some() && stock != owned)
        .map(|((entry, arguments), (stock, owned))| Difference { state, question: format!("{entry:#x}{arguments:x?}"), stock: *stock, owned: *owned }).collect();
    found.extend(drawn.actions.iter().zip(stock.2.iter().zip(&owned.2)).filter(|(_, (stock, owned))| stock.is_some() && stock != owned).map(|((entry, arguments), (stock, owned))| {
        let what = |done: &Done| done.as_ref().map(|(effects, answer, _)| format!("{answer} {effects:x?}"));
        Difference { state, question: format!("{entry:#x}{arguments:x?}: {:?} / {:?}", what(stock), what(owned)), stock: None, owned: None }
    }));
    if stock.1 != owned.1 { found.push(Difference { state, question: "memory".into(), stock: None, owned: None }); }
    found
}

fn report() -> Result<bool> {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let ([image4, image5, elf, states, output], with_faults) = (match arguments.as_slice() {
        [a, b, c, d, e] => ([a, b, c, d, e], false),
        [a, b, c, d, e, word] if word == "faults" => ([a, b, c, d, e], true),
        _ => return Err(USAGE.into()),
    });
    let images = [read(&PathBuf::from(image4))?, read(&PathBuf::from(image5))?];
    let images = [images[0].as_slice(), images[1].as_slice()];
    let elf = read(&PathBuf::from(elf))?;
    let states: u64 = states.parse().map_err(|error| format!("states: {error}"))?;
    let placed: Vec<_> = replaced().map(|(start, bytes)| (start, start + bytes)).chain([LINKED]).collect();
    let link = sections(&elf, &placed)?;
    let threads = 4;
    let parts = on_threads(threads, |thread| -> Result<_> {
        let (mut stock, mut owned) = (Guest::open(images, None, None)?, Guest::open(images, Some(&link), None)?);
        let (mut different, mut without, mut asked) = (Vec::new(), BTreeMap::new(), 0);
        for state in (thread as u64 + 1..=states).step_by(threads) {
            let drawn = draw(state);
            let (theirs, ours) = (answers(&mut stock, &drawn)?, answers(&mut owned, &drawn)?);
            asked += theirs.0.len() + theirs.2.len();
            for ((entry, _), answer) in drawn.questions.iter().zip(&theirs.0) { if answer.is_none() { *without.entry(*entry).or_insert(0) += 1; } }
            for ((entry, _), done) in drawn.actions.iter().zip(&theirs.2) { if done.is_none() { *without.entry(*entry).or_insert(0) += 1; } }
            if different.len() < 20 { different.extend(compare(state, &drawn, &theirs, &ours)); }
        }
        Ok((different, without, asked, std::mem::take(&mut stock.state.get_mut().executed), std::mem::take(&mut owned.state.get_mut().executed)))
    }).into_iter().collect::<Result<Vec<_>>>()?;
    let mut report = Report { link: sha256(&elf), states, answers: 0, without_picture: BTreeMap::new(), different: Vec::new(), never_reached: BTreeMap::new(), owned_never_reached: Vec::new(), faults: None };
    let (mut stock_ran, mut owned_ran) = (BTreeSet::new(), BTreeSet::new());
    for (different, without, asked, stock, owned) in parts {
        report.different.extend(different);
        report.answers += asked;
        for (entry, count) in without { *report.without_picture.entry(entry).or_insert(0) += count; }
        stock_ran.extend(stock);
        owned_ran.extend(owned);
    }
    let word = |base: u32, image: &[u8], at: u32| u32::from_le_bytes(image[(at - base) as usize..][..4].try_into().unwrap());
    for (start, bytes) in extents() {
        // Only words that do something: a fault can be made of them.
        let missed: Vec<_> = (start..start + bytes).step_by(4).filter(|at| !stock_ran.contains(at) && fault(word(IMAGE5, images[1], *at)).is_some()).collect();
        if !missed.is_empty() { report.never_reached.insert(start, missed); }
    }
    let code: Vec<_> = link.iter().filter(|(start, _)| *start >= LINKED.0 && *start < LINKED.1)
        .flat_map(|(start, bytes)| (0..bytes.len() as u32 / 4).map(move |at| (start + 4 * at, word(*start, bytes, start + 4 * at)))).collect();
    report.owned_never_reached = code.iter().filter(|(at, word)| !owned_ran.contains(at) && fault(*word).is_some()).map(|(at, _)| *at).collect();
    if with_faults && report.different.is_empty() {
        let broken: Vec<_> = code.iter().filter(|(at, _)| owned_ran.contains(at)).filter_map(|(at, word)| fault(*word).map(|word| Mutation { address: *at, word })).collect();
        let few = states.min(400);
        let unnoticed = on_threads(threads, |thread| -> Result<Vec<Mutation>> {
            let mut stock = Guest::open(images, None, None)?;
            let expected = (1..=few).map(|state| { let drawn = draw(state); let seen = answers(&mut stock, &drawn)?; Ok((state, drawn, seen)) }).collect::<Result<Vec<_>>>()?;
            broken.iter().skip(thread).step_by(threads).filter_map(|mutation| {
                let mut owned = match Guest::open(images, Some(&link), Some(*mutation)) { Ok(guest) => guest, Err(error) => return Some(Err(error)) };
                // A broken link may also stop or never end.
                let noticed = expected.iter().any(|(state, drawn, seen)| answers(&mut owned, drawn).map_or(true, |ours| !compare(*state, drawn, seen, &ours).is_empty()));
                (!noticed).then_some(Ok(*mutation))
            }).collect()
        }).into_iter().collect::<Result<Vec<_>>>()?.concat();
        report.faults = Some(Faults { broken: broken.len(), unnoticed });
    }
    let missed: usize = report.never_reached.values().map(Vec::len).sum();
    println!("{} states, {} answers, {} without a picture; {} different; {missed} of stock's words and {} of ours never reached{}", states, report.answers, report.without_picture.values().sum::<usize>(),
        report.different.len(), report.owned_never_reached.len(), report.faults.as_ref().map_or(String::new(), |faults| format!("; {} faults, {} unnoticed", faults.broken, faults.unnoticed.len())));
    write(&PathBuf::from(output), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(report.different.is_empty())
}

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => { eprintln!("pictures-replay: {error}"); ExitCode::FAILURE }
    }
}
