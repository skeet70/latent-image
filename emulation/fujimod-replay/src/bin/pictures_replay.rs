//! Asks stock and `//replacement/develop:pictures-image` the same questions about drawn pictures: every answer and every word of
//! the pictures' memory must be stock's. The report lists stock's instructions no question reached. `faults` breaks one word at a time
//! of the owned link.
use fujimod_emulator_cpu::{Cpu, Hook, HookRange, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, replay::{UNDEFINED, fault, get, on_threads, put, sections, set, words}};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "pictures-replay LOADER IMAGE4 IMAGE5 LINK_ELF STATES OUTPUT_JSON [faults]";
/// Stock's copy and division lie in the loader.
const LOADER: u32 = 0x40000;
const IMAGE4: u32 = 0x61c400;
const IMAGE5: u32 = 0xbf1a00;
const RAM_BYTES: usize = 0x2000000;
const END: u32 = 0x60000000;
const STACK: u32 = 0x60020000;
const RETURN: u32 = 0xe12fff1e;
/// Where stock reports a picture that is not there. It does not come back from it in a state worth comparing.
const REPORT: u32 = 0xe87944;
const LINKED: (u32, u32) = (0xaca420, 0xae0000);
/// Holds the link and every extent.
const TRACED: (u32, u32) = (0xac0000, 0xec0000);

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
const ACTIONS: [(u32, u32); 22] = [(0xe81f58, 180), (0xe6ebf0, 404), (0xe80e84, 2992), (0xe6dec4, 272), (0xe7befc, 740), (0xe7bd78, 388), (0xe83dc0, 664), (0xe843d4, 4004), (0xe8659c, 1616), (0xe85a4c, 1688), (0xe7d6f0, 3060), (0xe755d0, 100), (0xe7ad80, 2116), (0xe6f280, 460), (0xe6f44c, 460), (0xe76fb8, 432), (0xe77d4c, 560), (0xe79608, 432), (0xe797b8, 432), (0xe7a3ec, 384), (0xe7a9e0, 928), (0xe79da8, 188)];
/// Code of stock that only actions reach, beside the pools and the notices' trace.
const ACTIONS_HELPERS: [(u32, u32); 43] = [
    (0xe7e438, 460), (0xe81d60, 504), (0xe88c2c, 112), (0xe88b88, 60), (0xe88a70, 56), (0xe88bc0, 100), (0xe6eb0c, 200), (0xe6ea34, 200), (0xe91f48, 184), (0xe92454, 24),
    (0xe80e10, 116), (0xe88d88, 148), (0xe8897c, 192), (0xe71fc8, 28), (0xe6e1d0, 184), (0xe86dec, 28),
    (0xe6dcf0, 56), (0xe6dd28, 92), (0xe6dd84, 112), (0xe6ede4, 384), (0xe6fff4, 88), (0xe75668, 168), (0xe75710, 376), (0xe7953c, 204), (0xe7e2ec, 48), (0xe7b61c, 612), (0xe7ba0c, 572), (0xe7a780, 608), (0xe8730c, 136), (0xe7edd0, 180),
    (0xe84058, 64), (0xe84164, 84), (0xe841b8, 540), (0xe88ed0, 144), (0xe7f324, 36), (0xe6e41c, 88), (0xe79e64, 432), (0xe7a018, 224), (0xe73d70, 176), (0xe79c0c, 408), (0xe7a56c, 532), (0xe87394, 92), (0xe88324, 204)];
const BEGIN_EVENT: u32 = 0xe843d4;
const RECEIVE: u32 = 0xe8659c;
const NEXT_EXPOSURE: u32 = 0xe83dc0;
const NEW_PICTURE: u32 = 0xe80e84;
const START_OPERATION: u32 = 0xe81f58;
/// What its task says of an operation.
const OPERATION_SAYS: u32 = 0xe6ebf0;
/// Each operation's context, and what a multiple exposure leaves for its next frame.
const CONTEXTS: (u32, usize) = (0x157dd40, 201 * 84);
const CARRIED: (u32, usize) = (0x1583710, 0x1c);
const CARRIES: u32 = 0x15967b4;
/// The context that an operation speaks with.
const SPEAKS: u32 = CONTEXTS.0 + 150 * 84;
const SEND: u32 = 0x72503c;
/// Words that stock leaves as they lay on its stack.
const START_WORDS: usize = 14;
/// What the program asked for, as a message that is kept.
const ASKED: (u32, usize) = (0x157dc28, 0x10c);
/// The series' number, then the part that runs.
const SERIES_NUMBER: u32 = 0x157dc00;
const FRAMES_TAKEN: u32 = 0x1595af8;
const FEWER_FRAMES: u32 = 0x1581f50;
const PICTURE_KIND: u32 = 0x1583fbc;
const PHASE_CHANGES: u32 = 0xe6dec4;
const FREE_WHEN_DONE: u32 = 0xe7bd78;
/// Which part of taking pictures runs.
const PHASE: u32 = 0x157dc04;
/// Stock stays here when there are not eight raw frames.
const NOT_EIGHT: [u32; 2] = [0xe7a7ac, 0xe7aa2c];
const ADVANCE: u32 = 0xe85a4c;
/// Stock also asks it to advance a picture that is not there.
const ADVANCE_ONE: u32 = 0xe85378;
const EVENTS: u32 = 217;
/// Those whose start is a step of the module with conditions of its own.
const OWN_STEPS: [u32; 7] = [8, 148, 151, 153, 177, 178, 210];
/// The message as the module keeps it, and the picture it is for.
const MESSAGE: (u32, usize) = (0x15ad430, 0x110);
const MESSAGE_PICTURE: u32 = 0x15ad53c;
const MESSAGE_KIND: u32 = 0x1583fb8;
/// The message as it comes, its data, and the picture that decoding it finds.
const SENT: u32 = 0x6000_3000;
const SENT_DATA: u32 = 0x6000_3100;
const DECODED: u32 = 0x6000_3f00;
/// Rows of code, what an operation says, the operation, the event, an action.
const MESSAGES: u32 = 0xe8a928;
const FROM_OPERATION: u32 = 0x9b00;
type Row = [u32; 5];
const CLASS: u32 = 0xe75490;
const EXPOSURE_NOTICES: [u32; 2] = [0xe6f280, 0xe6f44c];
const ENDED_NOTICE: u32 = 0xe77d4c;
const HAS_ROOM: u32 = 0xe7a3ec;
const TAKE_FRAME: u32 = 0xe7a9e0;
const TAKE_STILL_BUFFER: u32 = 0xe79da8;
/// Those with a size in each aspect; stock divides by it.
const PROFILES: [u32; 3] = [0, 1, 2];
const REQUEST: u32 = 0xe7ad80;
const ARRIVED: u32 = 0xe7d6f0;
const MARK_SERIES: u32 = 0xe755d0;
const ARRIVED_NOTICE: u32 = 0x103;
const SERIES_FILLED: u32 = 0x113;
/// Called when an exposure's levels are ready.
const LEVELS_READY: u32 = 0x6000_1100;
/// Finds faces in the area that it writes for its caller.
const DETECTOR_RUN: u32 = 0xe8f8b4;
const DETECTOR_WANTED: u32 = 0xe75bf8;
const EXPOSURE_RECORD: u32 = 0xeb3464;
const EXPOSURE_RECORDS: u32 = 0x1c9_0000;
const DETECTOR: u32 = 0x157c458;
const FOUND_FACES: u32 = 0x1583730;
/// The levels' words, then the faces of a series, a scratch copy and those of the screen.
const FACE_COPIES: (u32, usize) = (0x15adb54, 0x16bc);
const LISTENER: u32 = 0x6000_1000;
/// What the exposure's request calls, by how many arguments each takes and what it answers.
const EXPOSURE_SERVICES: [(u32, usize, Answers); 24] = [
    (0xe8f738, 1, Answers::Nothing), (0xeecd94, 0, Answers::Nothing), (0x72dc5c, 1, Answers::Nothing), (0xe88448, 2, Answers::Nothing), (0xe7b9a8, 2, Answers::Nothing), (0x73a8e0, 2, Answers::Nothing),
    (LEVELS_READY, 1, Answers::Nothing),
    (0xe52950, 5, Answers::Nothing), (0xeb2eb8, 1, Answers::Block), (0x7378cc, 1, Answers::Nothing), (0xe76504, 1, Answers::Nothing), (EXPOSURE_RECORD, 1, Answers::Block),
    (0x75db54, 2, Answers::Nothing), (0x75dbb4, 2, Answers::Nothing), (0x75db84, 2, Answers::Nothing), (0xeb2bb0, 1, Answers::Word), (0xe884c4, 1, Answers::Word), (0xe883f0, 2, Answers::Block),
    (0xeb2b5c, 1, Answers::Word), (0xeb2fd8, 1, Answers::Word), (0xeb30f8, 1, Answers::Word), (0xeb3218, 1, Answers::Word), (0xeb3338, 1, Answers::Word), (0xef9064, 15, Answers::Nothing),
];
/// What events and messages call.
const STEP_SERVICES: [(u32, usize, Answers); 66] = [
    (0xe4e830, 2, Answers::Nothing), (0x72d334, 1, Answers::Nothing), (0x730cc4, 0, Answers::Word), (0x730bac, 0, Answers::Word), (0x730bec, 0, Answers::Word), (0x730c2c, 2, Answers::Word), (0x730c80, 0, Answers::Word), (0x72d730, 0, Answers::Word), (0xe7c7fc, 1, Answers::Picture), (0xeb2838, 1, Answers::Block), (0x7393a8, 1, Answers::Word), (0x739114, 1, Answers::Word), (0xeb26ac, 1, Answers::Word), (0xe6e8bc, 2, Answers::Nothing), (0xeb276c, 1, Answers::Nothing), (0xeb288c, 1, Answers::Nothing), (0xeb2a90, 1, Answers::Nothing), (0xeb2cd0, 1, Answers::Nothing), (0xeb2df0, 1, Answers::Nothing), (0xeb2f0c, 1, Answers::Nothing), (0xeb302c, 1, Answers::Nothing), (0xeb314c, 1, Answers::Nothing), (0xeb338c, 1, Answers::Nothing), (0xeb326c, 1, Answers::Nothing), (0xe88cc0, 1, Answers::Nothing), (0xe87a6c, 1, Answers::Block), (0xe92328, 1, Answers::Nothing), (0xe87b0c, 1, Answers::Nothing),
    (0xe80318, 2, Answers::Nothing), (0xe81a34, 0, Answers::Nothing), (0xe750b8, 1, Answers::Nothing), (0xe7c1e0, 1, Answers::Picture), (0xe7e31c, 2, Answers::Nothing), (0x733dd0, 1, Answers::Word), (0xe91d50, 2, Answers::Nothing), (0xe87dd4, 0, Answers::Nothing),
    (0xe6daa4, 3, Answers::Nothing), (0xe7ed60, 1, Answers::Nothing), (0xe8d82c, 2, Answers::Nothing), (0xe7a2c4, 0, Answers::Nothing), (0xe6e368, 2, Answers::Nothing), (0xe6dfd4, 1, Answers::Nothing), (0xe6f720, 1, Answers::Nothing),
    (0xe79124, 1, Answers::Nothing), (0xe78b1c, 1, Answers::Nothing),
    (0xe786f4, 1, Answers::Nothing), (0xe7cb78, 1, Answers::Flag), (0xe6ff08, 1, Answers::Nothing), (0xe785b0, 1, Answers::Nothing), (0xe784d4, 1, Answers::Nothing),
    (0xe7498c, 1, Answers::Flag), (0xe73e20, 1, Answers::Nothing), (0xe75888, 1, Answers::Flag), (0xe7e90c, 0, Answers::Nothing), (0xe76580, 1, Answers::Nothing),
    (0xe7b880, 1, Answers::Flag), (0xe838bc, 1, Answers::Nothing), (0xe6ed98, 1, Answers::Nothing), (0xe7f67c, 1, Answers::Nothing),
    (0xe7f454, 1, Answers::Nothing), (0xe6dac8, 1, Answers::Nothing), 
    (0xe804c0, 1, Answers::Nothing), (0xe77888, 1, Answers::Nothing), (ADVANCE_ONE, 1, Answers::Nothing),
    (0xe7ee84, 0, Answers::Decoded), (0xe7f348, 2, Answers::Nothing),
];
#[derive(Clone, Copy)]
enum Answers { Nothing, Word, Block, Flag, Picture, Decoded }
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
/// Writes the entries nobody has.
const POOL_UNUSED: u32 = 0xe46f20;
/// Without an effect here: the report of a missing picture, a missing listener, a text for a developer, and the critical pair.
const NOTES: [u32; 5] = [0xe881e8, 0xeb0498, 0x726658, 0x7235d8, 0x7236b0];
/// Stock keeps one more frame than it has places for, on its stack.
const OVERFLOW: u32 = 0xe7ab20;
const SERVICES: [u32; 17] = [SEND, TASK_OF_ORDER, THIS_TASK, POOL_UNUSED, COPY_OF_IMAGE4, COPY, DETECTOR_RUN, DETECTOR_WANTED, LISTENER, POOL_FREE, POOL_SIZE, POOL_NEXT, POOL_AT, POOL_OWNED, POOL_TAKE, POOL_KEEP, POOL_GIVE_BACK];
/// Its fast path needs a floating point unit.
const COPY: u32 = 0x4357c;
const TASK_OF_ORDER: u32 = 0xe86d30;
const THIS_TASK: u32 = 0x723cb8;
const COPY_OF_IMAGE4: u32 = 0x722054;
const POOLS: u32 = 0x1c0_0000;
const POOL_BYTES: u32 = 0x1000;
const ENTRY_BYTES: u32 = 0x1c;
/// Frames that a series shares.
const SHARED: u32 = 0x157_d484;

/// Stock's list of awaited events, which ours does not keep.
const EVENT_LIST: (u32, u32) = (0x15aff70, 0x15b0000);

/// The task that runs the order.
const ORDER_TASK: u32 = 0x157bdf0;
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
/// A new picture may take the next one.
const STATES_HELD: u32 = PICTURES + 1;
/// What a run may write and what is compared: the records and the pictures' states.
const COMPARED: [(u32, usize); 20] = [CONTEXTS, CARRIED, (SERIES_NUMBER, 8), (FRAMES_TAKEN, 4), (PLACES, 1608), (DETECTOR, 0x7a0), (FOUND_FACES, 0x74c), (SETTINGS_WORDS, 0x20), (SMALL_IMAGE, 0x30), FACE_COPIES, (DARK_FRAME_RUNS, 4), (SMALL_IMAGE_PLACE, 4), (BLOCKS, 0x400), (RECORDS, 0x1000), (STATES, (STATE_BYTES * STATES_HELD) as usize), (MESSAGE.0, MESSAGE.1), (MESSAGE_KIND, 4), (SHARED, 0x680), (WANTED, 0x10), (RESULTS, 8)];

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
/// Words that ran, from `TRACED` on.
struct Executed(Vec<bool>);
impl Executed {
    /// The link's own words that ran.
    fn take_linked(&mut self) -> Vec<u32> {
        let first = (LINKED.0 - TRACED.0) / 4;
        let words = &mut self.0[first as usize..((LINKED.1 - TRACED.0) / 4) as usize];
        (0..).zip(words).filter_map(|(at, ran)| std::mem::take(ran).then_some(LINKED.0 + 4 * at)).collect()
    }
    fn insert(&mut self, address: u32) { self.0[((address - TRACED.0) / 4) as usize] = true; }
    fn take(&mut self) -> BTreeSet<u32> { self.0.iter().enumerate().filter(|(_, ran)| **ran).map(|(at, _)| TRACED.0 + 4 * at as u32).collect() }
}
struct State { executed: Executed, reported: bool, failure: Option<String>, stops: BTreeMap<String, usize>, pools: Pools, asked: [u32; 2], listener_arguments: usize, effects: Vec<Effect> }
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State> }
/// The CPU drops first: its hooks and mappings point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, _context: Box<Context>, ram: Backing }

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
            // A full series is told in its own form, before the exposure's notice.
            given.truncate(if a == SERIES_FILLED { 14 } else { state.listener_arguments });
            // The small image and the detector's area lie on the caller's stack.
            if a == ARRIVED_NOTICE {
                let (at, bytes) = match given.len() { 14 => (3, 28), 15 => (8, 16), _ => (0, 0) };
                if bytes != 0 { let pointed = words(cpu, given[at], bytes)?; given.splice(at..=at, pointed); }
            }
            state.effects.push((address, given));
            0
        }
        DETECTOR_RUN => {
            put(cpu, c, &[1, 2, 3, 4].map(|at| pools.mixed(&[at]) % 4000))?;
            state.effects.push((address, vec![a, b, d]));
            0
        }
        DETECTOR_WANTED => { state.effects.push((address, vec![a])); u32::from(pools.mixed(&[a, address]) % 3 == 0) }
        COPY | COPY_OF_IMAGE4 => { let mut copied = vec![0; c as usize]; cpu.read_memory(b.into(), &mut copied)?; cpu.write_memory(a.into(), &copied)?; a }
        SEND => {
            let [head, bytes, data] = words(cpu, b, 12)?[..] else { unreachable!() };
            if bytes > 0x100 { return Err("a message too long".into()); }
            let mut given = words(cpu, data, bytes as usize)?;
            if head & 0xffff == 0x1b00 { given.truncate(START_WORDS); if let Some(frames) = given.get_mut(6) { *frames &= 0xffff; } }
            given.splice(0..0, [a, head, bytes]);
            state.effects.push((address, given));
            u32::from(pools.mixed(&[a, head]) % 4 == 0)
        }
        TASK_OF_ORDER => words(cpu, ORDER_TASK, 4)?[0],
        THIS_TASK => pools.mixed(&[address]),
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
        POOL_UNUSED => {
            let unused: Vec<_> = (0..pools.size).filter(|&at| pools.mixed(&[a, at, address]) % 5 < 2).map(|at| pools.at(a, at)).chain([0; 8]).take(c as usize).collect();
            put(cpu, b, &unused)?;
            0
        }
        POOL_GIVE_BACK => { state.effects.push((address, words(cpu, a, 12)?)); 0 }
        _ => match EXPOSURE_SERVICES.iter().chain(&STEP_SERVICES).find(|service| service.0 == address) {
            Some(&(_, count, answers)) => {
                let mut given = vec![a, b, c, d];
                if count > 4 { given.extend(words(cpu, get(cpu, arm::CORE[13])?, 4 * (count - 4))?); }
                given.truncate(count);
                let mixed = pools.mixed(&given).wrapping_add(address);
                // A getter: how often it is asked is no matter.
                if address != EXPOSURE_RECORD && (address, a) != (ADVANCE_ONE, u32::MAX) { state.effects.push((address, given)); }
                match answers { Answers::Nothing => 0, Answers::Flag => mixed % 2, Answers::Picture => mixed % PICTURES, Answers::Decoded => words(cpu, DECODED, 4)?[0], Answers::Word => mixed, Answers::Block => if address == EXPOSURE_RECORD { EXPOSURE_RECORDS + mixed % 16 * 0x80 } else { BLOCKS + mixed % 0xe0 * 4 } }
            }
            // What a row of the messages has done.
            None => { if !NOTES.contains(&address) { state.effects.push((address, vec![a])); } 0 }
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
    fn open(images: [&[u8]; 3], link: Option<&Link>, mutation: Option<Mutation>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        unsafe { cpu.map_backing(0, RAM_BYTES, 7, NonNull::new(ram.as_ptr()).ok_or("null RAM")?)? };
        cpu.map_zeroed(u64::from(END), 0x30000, 7)?;
        let state = Box::new(UnsafeCell::new(State { executed: Executed(vec![false; ((TRACED.1 - TRACED.0) / 4) as usize]), reported: false, failure: None, stops: BTreeMap::new(), pools: Pools::default(), asked: [0; 2], listener_arguments: 0, effects: Vec::new() }));
        let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
        let data = (&raw mut *context).cast();
        for (address, image) in [LOADER, IMAGE4, IMAGE5].into_iter().zip(images) { cpu.write_memory(u64::from(address), image)?; }
        let traced = if let Some(link) = link {
            for (start, bytes) in extents() { put(&*cpu, start, &vec![UNDEFINED; (bytes / 4) as usize])?; }
            for (address, bytes) in link { cpu.write_memory(u64::from(*address), bytes)?; }
            vec![(LINKED.0, LINKED.1 - LINKED.0)]
        } else { extents().collect() };
        unsafe {
            for at in [REPORT, OVERFLOW, NOT_EIGHT[0], NOT_EIGHT[1], END].map(u64::from) { cpu.install_hook(Hook::Instruction { callback: stop, data, range: HookRange::Inclusive { begin: at, end: at } })?; }
            for (start, bytes) in traced { cpu.install_hook(Hook::Instruction { callback: trace, data, range: HookRange::Inclusive { begin: u64::from(start), end: u64::from(start + bytes - 1) } })?; }
        }
        let served: BTreeSet<u32> = SERVICES.into_iter().chain(NOTES).chain(EXPOSURE_SERVICES.map(|service| service.0)).chain(STEP_SERVICES.map(|service| service.0))
            .chain(rows(images[2]).iter().map(|row| row[4]).filter(|&action| action != 0)).collect();
        for at in served {
            put(&*cpu, at, &[RETURN])?;
            unsafe { cpu.install_hook(Hook::Instruction { callback: service, data, range: HookRange::Inclusive { begin: at.into(), end: at.into() } })? };
        }
        put(&*cpu, END, &[RETURN])?;
        if let Some(Mutation { address, word }) = mutation { put(&*cpu, address, &[word])?; }
        Ok(Self { cpu, state, _context: context, ram })
    }
    fn ask(&mut self, entry: u32, arguments: &[u32]) -> Result<Answer> {
        let cpu = &*self.cpu;
        self.state.get_mut().reported = false;
        set(cpu, arm::CPSR, 0x13)?;
        for (register, value) in arm::CORE.iter().zip(arguments.iter().copied().chain([0x11111111, 0x22222222, 0x33333333])).take(4) { set(cpu, *register, value)?; }
        // What the run before left would hide a store that is missing.
        put(cpu, STACK - 0x600, &[0xd1d1_d1d1; 0x180])?;
        put(cpu, STACK, arguments.get(4..).unwrap_or_default())?;
        set(cpu, arm::CORE[13], STACK)?;
        set(cpu, arm::CORE[14], END)?;
        let run = cpu.run(Run { begin: u64::from(entry), until: Some(u64::from(END)), watchdog_us: 0, instructions: Some(3_000_000) });
        let state = self.state.get_mut();
        if let Some(failure) = state.failure.take() { return Err(failure); }
        if state.reported || run.is_err() {
            *state.stops.entry(format!("{entry:#x}: {}", run.err().map_or("reported".into(), |error| format!("{error:?}")))).or_insert(0) += 1;
            return Ok(None);
        }
        let at = get(cpu, arm::CORE[15])?;
        if at != END {
            *state.stops.entry(format!("{entry:#x}: does not end, {at:#x}")).or_insert(0) += 1;
            return Ok(None);
        }
        get(cpu, arm::CORE[0]).map(Some)
    }
    /// The part of the RAM below `RAM_BYTES`, which the guest maps from 0.
    fn ram(&mut self, address: u32, bytes: usize) -> Option<&mut [u8]> {
        let start = address as usize;
        (start + bytes <= RAM_BYTES).then(|| unsafe { std::slice::from_raw_parts_mut(self.ram.as_ptr().cast::<u8>().add(start), bytes) })
    }
    fn restore(&mut self, memory: &[(u32, Vec<u8>)]) -> Result<()> {
        for (address, bytes) in memory {
            match self.ram(*address, bytes.len()) {
                Some(ram) => ram.copy_from_slice(bytes),
                None => self.cpu.write_memory(u64::from(*address), bytes)?,
            }
        }
        Ok(())
    }
    /// A digest of the compared memory.
    fn compared(&mut self) -> Result<u64> {
        let mut digest = 0u64;
        let mut held = Vec::new();
        for &(address, bytes) in &COMPARED {
            if address as usize + bytes > RAM_BYTES { held.resize(bytes, 0); self.cpu.read_memory(u64::from(address), &mut held)?; }
            let held = match self.ram(address, bytes) { Some(ram) => &*ram, None => &held[..] };
            for word in held.chunks_exact(4) { digest = (digest ^ u64::from(u32::from_le_bytes(word.try_into().unwrap()))).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29); }
        }
        Ok(digest)
    }
}

/// Stock's table of messages.
fn rows(image5: &[u8]) -> Vec<Row> {
    let table = &image5[(MESSAGES - IMAGE5) as usize..];
    let row = |bytes: &[u8]| [0, 1, 2, 3, 4].map(|at| u32::from_le_bytes(bytes[4 * at..][..4].try_into().unwrap()));
    table.chunks_exact(20).map(row).take_while(|row| row[0] & 0xffff != 0).collect()
}

/// Stock's code that the link replaces.
fn replaced() -> impl Iterator<Item = (u32, u32)> { OF_PICTURE.into_iter().chain(OTHERS).chain(ACTIONS) }
fn extents() -> impl Iterator<Item = (u32, u32)> { replaced().chain(ACTIONS_HELPERS) }

struct Drawn { memory: Vec<(u32, Vec<u8>)>, questions: Vec<(u32, Vec<u32>)>, actions: Vec<(u32, Vec<u32>)>, pools: Pools }

fn put_word(records: &mut [u32], picture: u32, offset: u32, value: u32) { records[((picture * RECORD_BYTES + offset) / 4) as usize] = value; }

/// Up to six pictures in up to three series, with everything a question reads. A series may lack a base, and a picture a frame.
fn draw(seed: u64, rows: &[Row]) -> Drawn {
    let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut order: Vec<u32> = (0..PICTURES).collect();
    for at in (1..order.len()).rev() { order.swap(at, dice.below(at as u32 + 1) as usize); }
    let amount = 1 + dice.below(PICTURES) as usize;
    let mut places = vec![u32::MAX; 402];
    let series_kinds = 1 + dice.below(3);
    let mut memory = Vec::new();
    let mut states = vec![0u32; (STATE_BYTES * STATES_HELD / 4) as usize];
    let plain = dice.below(3) == 0;
    let size = dice.of(&[8, 8, 8, 5, 6, 7]);
    let composed = dice.below(3) == 0;
    for (at, &picture) in order.iter().enumerate() {
        if at < amount { places[2 * at] = picture; places[2 * at + 1] = dice.of(&[1, 1, 1, 1, 2, 0]); }
        let mut field = |offset: u32, value: u32| states[((picture * STATE_BYTES + offset) / 4) as usize] = value;
        let drive = if plain { 0 } else { dice.below(9) };
        for (offset, value) in [
            (0x4a8, drive), (0x4ac, dice.of(&[0, 0, 1, 2])), (0x4b4, if composed { dice.of(&[0x19, 0x1a]) } else { dice.of(&[0, 1, 0xf, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e, 0x20, 0x2c]) }),
            (0x4e8, dice.below(5)), (0x5a0, dice.of(&[1, 1, 0, 2])), (0x5c4, dice.of(&[1, 1, 0])), (0x640, dice.below(3)), (0x710, dice.word()),
            (0x1680, dice.below(3) | dice.below(3) << 16), (0x27ac, dice.of(&[0, 0, 1, 2])), (0x2fa0, 40 + dice.below(series_kinds)), (0x2fb8, dice.below(2)),
            (0x3098, PLANS + 0x60 * dice.below(4)),
            (0x78, if size == 8 { 0 } else { dice.of(&[1, 0xb]) }), (0x644, dice.of(&PROFILES)), (0x4f0, dice.below(4)), (0x578, dice.below(3)), (0x2770, dice.of(&[0, 0, 0, 1])), (0x2774, dice.of(&[0, 0, 0, 1])), (0x277c, dice.of(&[0, 0, 0, 1])),
            (0x322c, dice.below(2)), (0x74c, dice.below(11)), (0x550, dice.of(&[0, 0x96, 0x97, 0x98, 0x99])), (0x5a8, dice.of(&[0, 0, 0, 1, 2])), (0x614, dice.of(&[0, 0, 0, 1])), (0x61c, dice.of(&[0, 0, 0, 1])),
            (0x27a4, dice.below(2)), (0x8c, dice.word() & !0xff | picture), (0x27cc, dice.below(2)), (0x275c, dice.below(2)), (0x600, dice.below(2)),
            (0x6c0, dice.word()), (0x2740, dice.below(3)), (0x2748, dice.below(3)), (0x323c, dice.word()), (0x27c8, 1), (0x63c, dice.below(3)), (0x27a8, dice.below(2)),
        ] { field(offset, value); }
    }
    for picture in 0..PICTURES {
        let used = order[..amount].contains(&picture) || dice.once();
        for (offset, value) in [(0x3268, u32::from(used)), (0x3228, BLOCKS + 0x200), (0x624, dice.below(3)), (0x5b0, dice.below(2)), (0x5e4, dice.below(2)), (0x5bc, dice.below(2)), (0x5cc, dice.of(&[4, 4, 0])), (0x2fb0, dice.below(9))] {
            states[((picture * STATE_BYTES + offset) / 4) as usize] = value;
        }
        if !used { for (offset, value) in [(0x4a8, dice.below(9)), (0x4ac, dice.of(&[0, 0, 1])), (0x4b4, dice.of(&[1, 1, 1, 0xf, 0x19, 0x1a, 0x1d, 0x1e, 0x2c])), (0x578, dice.below(3)), (0x710, dice.word()), (0x5a8, dice.word()), (0x550, dice.word())] { states[((picture * STATE_BYTES + offset) / 4) as usize] = value; } }
        // What a multiple exposure hands on, and a word that a new picture clears.
        for offset in [0x2764, 0x66c, 0x71c, 0x720, 0x730, 0x1658, 0x2224, 0x2228, 0x2230, 0x2234, 0x2244] { states[((picture * STATE_BYTES + offset) / 4) as usize] = dice.word(); }
        for offset in (0x424..0x498).step_by(4) { states[((picture * STATE_BYTES + offset) / 4) as usize] = 200 + dice.below(4000); }
        states[((picture * STATE_BYTES + 0x70c) / 4) as usize] = dice.below(2);
        for face in 0..10 {
            let at = |offset: u32| ((picture * STATE_BYTES + 0x74c + face * 184 + offset) / 4) as usize;
            for offset in [12, 16, 20, 24] { states[at(offset)] = dice.below(5000); }
            states[at(0x90)] = dice.of(&[0, 0, 0, 0, 0, 0, 0, 1, 2]);
        }
    }
    memory.push((PLACES, places.clone()));
    memory.push((STATES, states));
    let mut records = vec![0u32; 0x400];
    // The next exposure may come.
    let goes_on = dice.below(3) == 0;
    for picture in 0..PICTURES {
        let mut put = |offset: u32, value: u32| records[((picture * RECORD_BYTES + offset) / 4) as usize] = value;
        for word in 0..2 { put(0x304 + 4 * word, dice.members()); }
        for word in 0..7 { put(0x30c + 4 * word, dice.members()); put(0x328 + 4 * word, dice.members()); put(0x344 + 4 * word, dice.members()); }
        if dice.once() {
            for word in 0..7 { let ended = records[((picture * RECORD_BYTES + 0x328 + 4 * word) / 4) as usize] | 0xaaaa_aaaa; put_word(&mut records, picture, 0x328 + 4 * word, ended); put_word(&mut records, picture, 0x30c + 4 * word, ended & dice.word()); }
        }
        if goes_on { for event in [1, 3, 5, 199, 35] { records[((picture * RECORD_BYTES + 0x328) / 4 + event / 32) as usize] |= 1 << (event % 32); } }
        let mut put = |offset: u32, value: u32| put_word(&mut records, picture, offset, value);
        put(0x3a8, dice.below(4) | dice.below(4) << 8);
        put(0x388, dice.of(&[0, 1, 2, 2, 2, 2]));
        for (offset, value) in [(0x38c, dice.of(&[0x81, 0x81, 0x96, 0x97, 0x98])), (0x390, dice.below(2)), (0x39c, dice.below(11))] { put(offset, value); }
        for (offset, value) in [(0x1f0, dice.word()), (0x204, dice.of(&[LISTENER, LISTENER, LISTENER, 0])), (0x20c, dice.word()), (0x210, dice.word()), (0x214, dice.word()), (0x21c, dice.word()), (0x380, dice.word())] { put(offset, value); }
    }
    let exposures = 1 + dice.below(4);
    records[((BEGUN - RECORDS) / 4) as usize] = exposures;
    records[((ENDS_WITH_LEFT - RECORDS) / 4) as usize] = dice.below(3) << (8 * (ENDS_WITH_LEFT % 4));
    records[((CARRIES - RECORDS) / 4) as usize] = dice.of(&[0, 1, 1]);
    memory.push((RECORDS, records));
    let taken = dice.below(4);
    memory.push((CONTEXTS.0, (0..201 * 21).map(|at| if at % 21 == 20 { u32::from(at / 21 < taken) } else { dice.word() }).collect()));
    memory.push((CARRIED.0, (0..7).map(|_| dice.word()).collect()));
    memory.push((ORDER_TASK, vec![dice.below(120)]));
    let flag = |dice: &mut Dice| dice.of(&[0u32, 0, 0, 0, 1, 2]);
    memory.push((FLAGS, vec![flag(&mut dice) | flag(&mut dice) << 8]));
    memory.push((STATE_BASE, vec![STATES]));
    memory.push((WANTED, vec![if goes_on { exposures + 1 } else { dice.of(&[exposures, exposures, 1, 2, 3]) }, dice.below(3), dice.word(), dice.below(3)]));
    memory.push((PHASE, vec![0x5a5a_5a5a]));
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
    let faces = |dice: &mut Dice| { let mut faces: Vec<_> = (0..0x1d0).map(|_| dice.below(5000)).collect(); faces[0] = dice.of(&[0, 1, 3, 10]); faces };
    let copies = (FACE_COPIES.0 + 0xfc, (0..3).flat_map(|_| faces(&mut dice)).collect());
    memory.push(copies);
    let mut found = faces(&mut dice);
    found.extend([dice.below(2), dice.of(&[u32::MAX, 0, 5]), dice.of(&[u32::MAX, 1, 7])]);
    memory.push((FOUND_FACES, found));
    memory.push((DETECTOR, vec![0x5a5a_5a5a; 0x1e8]));
    memory.push((EXPOSURE_RECORDS, (0..0x200).map(|_| dice.of(&[LEVELS_READY, 0])).collect()));
    memory.push((CONFIGURATION + 0xa014, vec![dice.below(2) << 8]));
    memory.push((CONFIGURATION + 0x254, vec![dice.below(8)]));
    memory.push((DARK_FRAME_RUNS, vec![0x5a5a_5a5a]));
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
    let asked = |dice: &mut Dice| { let mut words: Vec<_> = (0..ASKED.1 / 4).map(|_| dice.word()).collect(); words[3] = dice.of(&[LISTENER, LISTENER, 0]); for at in [4, 7] { words[at] = dice.below(3); } words };
    let kept = asked(&mut dice);
    memory.push((ASKED.0, kept));
    let mut message = asked(&mut dice);
    message.push(dice.word());
    memory.push((MESSAGE.0, message));
    memory.push((SERIES_NUMBER, vec![dice.word()]));
    memory.push((FRAMES_TAKEN, vec![dice.below(if (0..amount).any(|at| places[2 * at + 1] == 1) { 4 } else { 1 }) | 0x5a5a_0000]));
    memory.push((FEWER_FRAMES, vec![dice.below(2)]));
    memory.push((PICTURE_KIND, vec![dice.word()]));
    memory.push((CONFIGURATION + 0x9f74, vec![dice.below(8) << 16]));
    memory.push((MESSAGE_KIND, vec![dice.word()]));
    memory.push((SENT_DATA, (0..0x40).map(|_| dice.word()).collect()));
    let mut actions: Vec<_> = (0..5).flat_map(|class| [0, 1].map(|first| (NEW_PICTURE, vec![order[0], class, first]))).collect();
    // A code, what an operation says and which one it is: of the table, near it, or of none.
    let message = |dice: &mut Dice| {
        let [code, said, operation, ..] = dice.of(rows);
        match dice.below(12) {
            0 => (0x93e0, said, operation),
            1 => (FROM_OPERATION, dice.of(&[53, 100, 104, 106, 254]), dice.below(52)),
            2 => (dice.of(&[0x1330, FROM_OPERATION]), dice.word(), operation),
            3 => (dice.of(&[0x1379, 0x133b, 0x133d, 0x137d, 0x137e, 0x9b08]), said, operation),
            _ => (code & 0xffff, said, if operation == 51 { dice.below(52) } else { operation }),
        }
    };
    for at in 0..amount as u32 {
        let picture = places[2 * at as usize];
        for (entry, _) in ACTIONS {
            match entry {
                // Called with the picture's own class, which the run asks for.
                NEW_PICTURE => {}
                START_OPERATION => for operation in [0, 1, 2, 6, 7, 0xb, 0xd, 0x10, 0x12, 0x15, 0x15, 0x1c, 0x1f, 0x20, 0x22, 0x24, 0x27, 0x2c, 0x2e, 0x2f, 0x30, dice.below(40) + 6] { actions.push((entry, vec![picture, operation])); },
                OPERATION_SAYS => {
                    for _ in 0..10 {
                        let (said, near, result, speaks) = (dice.of(rows)[1], dice.below(20), dice.below(10), dice.word());
                        actions.push((entry, vec![picture, dice.of(&[8, 9, said, said, near]), result, speaks]));
                    }
                }
                TAKE_FRAME => for shutter in 0..2 { actions.push((entry, vec![picture, 0, shutter, RESULTS, RESULTS + 4])); },
                REQUEST => for shutter in 0..2 { let class = dice.of(&[0, 1, 2, 3, 4]); actions.push((entry, vec![picture, shutter, class])); },
                BEGIN_EVENT => for _ in 0..40 { let event = if dice.below(3) == 0 { dice.of(&OWN_STEPS) } else { dice.below(EVENTS) }; actions.push((entry, vec![picture, event])); },
                RECEIVE => for _ in 0..12 {
                    let (code, said, operation) = message(&mut dice);
                    let (length, decoded) = (dice.of(&[0, 1, 7, 20, 20, 20, 64]), if dice.below(8) == 0 { u32::MAX } else { picture });
                    actions.push((entry, vec![picture, code, said, operation, length, decoded]));
                },
                ADVANCE => for _ in 0..6 { let (code, said, operation) = message(&mut dice); actions.push((entry, vec![picture, code, said, operation])); },
                PHASE_CHANGES => for over in 0..2 { actions.push((entry, vec![picture, over])); },
                FREE_WHEN_DONE => for pool in [20, 26, 31, 22] { actions.push((entry, vec![picture, pool, dice.below(18)])); },
                MARK_SERIES => actions.push((entry, vec![picture, dice.below(217)])),
                TAKE_STILL_BUFFER => for shutter in 0..2 { actions.push((entry, vec![picture, 0, shutter, RESULTS])); },
                _ => actions.push((entry, vec![picture])),
            }
        }
    }
    let pools = Pools { seed: dice.word(), size, free: [0; 3].iter().fold(0, |all, _| all << 4 | dice.of(&[0, 1, 2, size, size])) };
    let memory = memory.into_iter().map(|(address, words)| (address, words.into_iter().flat_map(u32::to_le_bytes).collect())).collect();
    Drawn { memory, questions, actions, pools }
}

fn act(guest: &mut Guest, drawn: &Drawn, entry: u32, arguments: &[u32]) -> Result<Done> {
    guest.restore(&drawn.memory)?;
    match (entry, arguments) {
        (NEW_PICTURE, &[_, _, 1]) => put(&*guest.cpu, BEGUN, &[0])?,
        (OPERATION_SAYS, &[picture, _, _, speaks]) => {
            put(&*guest.cpu, SPEAKS, &[STATES + picture * STATE_BYTES, speaks % 51])?;
            put(&*guest.cpu, SPEAKS + 0x34, &[speaks])?;
        }
        (RECEIVE, &[_, code, said, operation, length, decoded]) => {
            put(&*guest.cpu, SENT, &[code | 0xa5c3_0000, length, SENT_DATA])?;
            if length >= 20 { put(&*guest.cpu, SENT_DATA + 12, &[said, operation])?; }
            if said % 2 == 0 { put(&*guest.cpu, SENT_DATA, &[0])?; }
            put(&*guest.cpu, MESSAGE.0 + 0x18, &[said, operation])?;
            put(&*guest.cpu, DECODED, &[decoded])?;
        }
        (ADVANCE, &[picture, code, said, operation]) => {
            put(&*guest.cpu, MESSAGE.0, &[code])?;
            put(&*guest.cpu, MESSAGE.0 + 0x18, &[said, operation])?;
            put(&*guest.cpu, MESSAGE_PICTURE, &[picture])?;
        }
        _ => {}
    }
    let Some(class) = guest.ask(CLASS, &arguments[..1])? else { return Ok(None) };
    let flags = words(&*guest.cpu, FLAGS, 4)?[0];
    // The one whose exposure is asked for.
    let asking = if entry == ADVANCE { words(&*guest.cpu, PLACES, 4)?[0] } else { arguments[0] };
    let Some(asking) = guest.ask(CLASS, &[asking])? else { return Ok(None) };
    let notice = if entry == BEGIN_EVENT { arguments[1] } else { 0 };
    let entry_of_notice = if notice == 148 { ARRIVED } else { entry };
    let of_exposure = EXPOSURE_NOTICES.contains(&entry) || matches!((entry_of_notice, class), (ARRIVED, 0 | 2)) || matches!((notice, class), (152, 0 | 2) | (151, 0 | 2 | 4) | (170 | 171, _));
    let state = guest.state.get_mut();
    state.pools = drawn.pools;
    state.asked = [0; 2];
    state.effects.clear();
    state.listener_arguments = match (entry_of_notice, class) {
        _ if of_exposure && flags & 0xff == 1 => 5,
        _ if of_exposure && flags >> 8 & 0xff == 1 => 3,
        _ if EXPOSURE_NOTICES.contains(&entry) => 15,
        (BEGIN_EVENT, _) if matches!(arguments[1], 153 | 177) => match class { 1 => 14, 3 => 8, _ => 15 },
        (BEGIN_EVENT, _) if notice == 146 => 15,
        (NEW_PICTURE, _) => 14,
        (NEXT_EXPOSURE | ADVANCE, _) => match asking { 1 | 2 => 14, 3 => 8, _ => 15 },
        (REQUEST, _) => match arguments[2] { 1 | 2 => 14, 3 => 8, _ => 15 },
        (_, 1) => 14,
        (ENDED_NOTICE | ARRIVED, 3) => 8,
        _ => 15,
    };
    let mut arguments = arguments.to_vec();
    if matches!(entry, TAKE_FRAME | TAKE_STILL_BUFFER) { arguments[1] = class; }
    if entry == OPERATION_SAYS { arguments = vec![SPEAKS, arguments[1], arguments[2]]; }
    if entry == RECEIVE { arguments = vec![SENT]; }
    if entry == ADVANCE { arguments.clear(); }
    if entry == PHASE_CHANGES { arguments.swap(0, 1); }
    if entry == NEW_PICTURE { arguments = vec![arguments[1]]; }
    // It finds the picture itself.
    if entry == REQUEST { arguments = vec![arguments[2], arguments[1]]; }
    let Some(answer) = guest.ask(entry, &arguments)? else { return Ok(None) };
    Ok(Some((std::mem::take(&mut guest.state.get_mut().effects), if matches!(entry, HAS_ROOM | RECEIVE | NEXT_EXPOSURE | FREE_WHEN_DONE) { answer } else { 0 }, guest.compared()?)))
}

/// Each answer; the memory after each state's questions.
type Seen = (Vec<Answer>, u64, Vec<Done>);
/// The services called, the answer of the one action that has one, and the memory after it.
type Done = Option<(Vec<Effect>, u32, u64)>;
fn answers(guest: &mut Guest, drawn: &Drawn) -> Result<Seen> {
    guest.restore(&drawn.memory)?;
    put(&*guest.cpu, EVENT_LIST.0, &[0; 0x24])?;
    let given = drawn.questions.iter().map(|(entry, arguments)| guest.ask(*entry, arguments)).collect::<Result<_>>()?;
    let after = guest.compared()?;
    let done = drawn.actions.iter().map(|(entry, arguments)| act(guest, drawn, *entry, arguments)).collect::<Result<_>>()?;
    Ok((given, after, done))
}

/// One of a state's questions or actions, by its place.
#[derive(Clone, Copy)]
enum Case { Question(usize), Action(usize) }
/// Whether one question alone gives something else than stock gave.
fn differs(guest: &mut Guest, drawn: &Drawn, stock: &Seen, case: Case) -> Result<bool> {
    match case {
        Case::Question(at) => {
            guest.restore(&drawn.memory)?;
            put(&*guest.cpu, EVENT_LIST.0, &[0; 0x24])?;
            let (entry, arguments) = &drawn.questions[at];
            let answer = guest.ask(*entry, arguments)?;
            Ok(stock.0[at].is_some() && (answer != stock.0[at] || guest.compared()? != stock.1))
        }
        Case::Action(at) => {
            let (entry, arguments) = &drawn.actions[at];
            let done = act(guest, drawn, *entry, arguments)?;
            Ok(stock.2[at].is_some() && done != stock.2[at])
        }
    }
}

#[derive(Serialize)]
struct Difference { state: u64, question: String, stock: Answer, owned: Answer }
#[derive(Serialize)]
struct Report { link: String, states: u64, answers: usize, without_picture: BTreeMap<u32, usize>, stock_stops: BTreeMap<String, usize>, different: Vec<Difference>, never_reached: BTreeMap<u32, Vec<u32>>, owned_never_reached: Vec<u32>, faults: Option<Faults> }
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
    let ([loader, image4, image5, elf, states, output], with_faults) = (match arguments.as_slice() {
        [a, b, c, d, e, f] => ([a, b, c, d, e, f], false),
        [a, b, c, d, e, f, word] if word == "faults" => ([a, b, c, d, e, f], true),
        _ => return Err(USAGE.into()),
    });
    let images = [read(&PathBuf::from(loader))?, read(&PathBuf::from(image4))?, read(&PathBuf::from(image5))?];
    let images = images.each_ref().map(Vec::as_slice);
    let elf = read(&PathBuf::from(elf))?;
    let states: u64 = states.parse().map_err(|error| format!("states: {error}"))?;
    let placed: Vec<_> = replaced().map(|(start, bytes)| (start, start + bytes)).chain([LINKED]).collect();
    let link = sections(&elf, &placed)?;
    let rows = rows(images[2]);
    let threads = 4;
    let parts = on_threads(threads, |thread| -> Result<_> {
        let (mut stock, mut owned) = (Guest::open(images, None, None)?, Guest::open(images, Some(&link), None)?);
        let (mut different, mut without, mut asked) = (Vec::new(), BTreeMap::new(), 0);
        for state in (thread as u64 + 1..=states).step_by(threads) {
            let drawn = draw(state, &rows);
            let (theirs, ours) = (answers(&mut stock, &drawn)?, answers(&mut owned, &drawn)?);
            asked += theirs.0.len() + theirs.2.len();
            for ((entry, _), answer) in drawn.questions.iter().zip(&theirs.0) { if answer.is_none() { *without.entry(*entry).or_insert(0) += 1; } }
            for ((entry, _), done) in drawn.actions.iter().zip(&theirs.2) { if done.is_none() { *without.entry(*entry).or_insert(0) += 1; } }
            if different.len() < 20 { different.extend(compare(state, &drawn, &theirs, &ours)); }
        }
        Ok((different, without, std::mem::take(&mut stock.state.get_mut().stops), asked, stock.state.get_mut().executed.take(), owned.state.get_mut().executed.take()))
    }).into_iter().collect::<Result<Vec<_>>>()?;
    let mut report = Report { link: sha256(&elf), states, answers: 0, without_picture: BTreeMap::new(), stock_stops: BTreeMap::new(), different: Vec::new(), never_reached: BTreeMap::new(), owned_never_reached: Vec::new(), faults: None };
    let (mut stock_ran, mut owned_ran) = (BTreeSet::new(), BTreeSet::new());
    for (different, without, stops, asked, stock, owned) in parts {
        for (stop, count) in stops { *report.stock_stops.entry(stop).or_insert(0) += count; }
        report.different.extend(different);
        report.answers += asked;
        for (entry, count) in without { *report.without_picture.entry(entry).or_insert(0) += count; }
        stock_ran.extend(stock);
        owned_ran.extend(owned);
    }
    let word = |base: u32, image: &[u8], at: u32| u32::from_le_bytes(image[(at - base) as usize..][..4].try_into().unwrap());
    for (start, bytes) in extents() {
        // Only words that do something: a fault can be made of them.
        let missed: Vec<_> = (start..start + bytes).step_by(4).filter(|at| !stock_ran.contains(at) && fault(word(IMAGE5, images[2], *at)).is_some()).collect();
        if !missed.is_empty() { report.never_reached.insert(start, missed); }
    }
    let code: Vec<_> = link.iter().filter(|(start, _)| *start >= LINKED.0 && *start < LINKED.1)
        .flat_map(|(start, bytes)| (0..bytes.len() as u32 / 4).map(move |at| (start + 4 * at, word(*start, bytes, start + 4 * at)))).collect();
    report.owned_never_reached = code.iter().filter(|(at, word)| !owned_ran.contains(at) && fault(*word).is_some()).map(|(at, _)| *at).collect();
    if with_faults && report.different.is_empty() {
        let broken: Vec<_> = code.iter().filter(|(at, _)| owned_ran.contains(at)).filter_map(|(at, word)| fault(*word).map(|word| Mutation { address: *at, word })).collect();
        // The questions and actions that run each word, and what stock answers to them.
        let prepared = on_threads(threads, |thread| -> Result<_> {
            let (mut stock, mut owned) = (Guest::open(images, None, None)?, Guest::open(images, Some(&link), None)?);
            (thread as u64 + 1..=states.min(150)).step_by(threads).map(|state| {
                let drawn = draw(state, &rows);
                let seen = answers(&mut stock, &drawn)?;
                let cases = (0..drawn.questions.len()).map(Case::Question).chain((0..drawn.actions.len()).map(Case::Action));
                let ran = cases.map(|case| { differs(&mut owned, &drawn, &seen, case)?; Ok((case, owned.state.get_mut().executed.take_linked())) }).collect::<Result<Vec<_>>>()?;
                Ok((drawn, seen, ran))
            }).collect::<Result<Vec<_>>>()
        }).into_iter().collect::<Result<Vec<_>>>()?.into_iter().flatten().collect::<Vec<_>>();
        let mut runs: BTreeMap<u32, Vec<(usize, Case)>> = BTreeMap::new();
        for (state, (_, _, ran)) in prepared.iter().enumerate() {
            for (case, words) in ran { for word in words { runs.entry(*word).or_default().push((state, *case)); } }
        }
        let unnoticed = on_threads(threads, |thread| -> Result<Vec<Mutation>> {
            broken.iter().skip(thread).step_by(threads).filter_map(|mutation| {
                let mut owned = match Guest::open(images, Some(&link), Some(*mutation)) { Ok(guest) => guest, Err(error) => return Some(Err(error)) };
                // A broken link may also stop or never end.
                let noticed = runs.get(&mutation.address).into_iter().flatten().any(|&(state, case)| { let (drawn, seen, _) = &prepared[state]; differs(&mut owned, drawn, seen, case).unwrap_or(true) });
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
