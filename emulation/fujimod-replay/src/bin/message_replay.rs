//! Compares an owned frame message of core 1's calculation task with stock: first on the inputs a recorded run gave it,
//! then on streams of made-up requests that start from one of those. Everything the message calls is stock's own code,
//! except the callback, the cache operations and the trace, which only record their arguments.
use fujimod_emulator_cpu::{Access, Cpu, Hook, HookRange, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::files::{read, sha256, write};
use fujimod_replay::linked_unit::{fault, Elf, Fault};
use serde::{de::IgnoredAny, Deserialize, Serialize};
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};


type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "message-replay 3c0c|3d00|3d01[@STOP]|3d02 PARENT_FFBOOT IMAGE5 CONFIGURATION UNIT_ELF OUTPUT_JSON RECORDING...\n       message-replay inputs 3c0c|3c0e|3d00|3d01|3d02 PARENT_FFBOOT CONFIGURATION RECORDING...";

const IMAGE5: u32 = 0xbf1a00;
const RAM_BYTES: usize = 0x2000000;
const ALIAS: u32 = 0x40000000;
const UNDEFINED: u32 = 0xe7f0def0;
const CHIP_RAM: (u32, usize) = (0x5ff0_0000, 0x100000);
const BANK: u32 = 0x1acd800;
const BANK_WORD: u32 = 0x96ca50;

const STUBS: u32 = 0x6000_0000;
const END: u32 = STUBS + 0xf00;
const LOG: u32 = STUBS + 0x1000;
const STACK: u32 = STUBS + 0x8000;
const CALLBACK: u32 = STUBS;
/// The cache clean, the cache invalidation and the trace.
const RECORDED: [u32; 3] = [0x740e3c, 0x740e74, 0x72872c];
const LIMIT: usize = 8_000_000;

type Unset = (fn(&Guest) -> Result<bool>, &'static [(u32, u32)]);

struct Message {
    site: &'static str,
    entry: u32,
    extent: (u32, u32),
    pieces: &'static [u32],
    /// Pieces a recording holds again after the call, at its site NAME-end.
    ends: &'static [u32],
    compared: &'static [(u32, u32)],
    /// What stock alone writes.
    unlike: &'static [(u32, u32)],
    /// Words that stock publishes from unset stack slots, and when it does.
    unset: Option<Unset>,
    /// A stock function the owned message does not call.
    dropped: Option<u32>,
    streams: u64,
    /// The word of the received message that holds the callback.
    callback: u32,
    stream: Stream,
}

const REQUEST: u32 = 0x146_00fc;
const SELECTION: u32 = 0x16d_4280;
const STATISTICS: u32 = 0x5ffe_c1b4;
const SUMS: u32 = 0x5ffe_d304;
const BALANCE_STATE: u32 = 0x16e_f820;
/// What the first step sets anew.
const SETTINGS: (u32, u32) = (0x7c, 0x158);
const EVALUATION_BOUNDS: u32 = 0x16d_4760;
/// Stock's live times are numbered from 0 to 30, and from 31 to 61 once more.
const EXPOSURE_TIMES: u32 = 31;
const EVALUATION_ANSWER: u32 = 0x16d_5420;
/// The head of the table of entries, which each evaluation writes.
const ENTRIES: u32 = 0x16c_dd40;
const AREAS: u32 = 0x5ffc_0140;
const SELECTED_STATISTICS: u32 = 0x5ff1_0000;
const HISTORIES: (u32, u32) = (0x146_0b46, 0x146_0da2);
const HISTORY_SLOT: u32 = 0x146_0b44;
/// Two numbers of weight tables in stock's colour correction, whose lookup has no end check.
const COLOUR_WEIGHTS: (u32, u32) = (0x6535, 0x653b);
/// The weights of the corrections by mode, signed halves.
const MODE_WEIGHTS: (u32, u32) = (0x6601, 0x6833);
/// In the lens data: 1 turns the corrections by mode off, as in every recording.
const MODE_WEIGHTS_OFF: u32 = 0x3e_0009;
const MEASUREMENT_ANSWER: u32 = 0x16d_4200;
/// The state's addresses of the areas and of the selected areas.
const AREA_ADDRESSES: u32 = 0x146_0ac0;
const GAINS: u32 = 0x146_06f0;
/// The configuration of the correction for highlights: limits and values by scene.
const HIGHLIGHT_KEYS: (u32, u32) = (0x4a70, 0x4ae0);
/// Fields that every evaluation sets: its corrections, the comparison with the frame before, and the records behind the
/// current record's number.
const EVALUATED: [(u32, u32); 3] = [(0x146_07b4, 0x146_0808), (0x16d_4160, 0x16d_41dc), (0x16d_47a4, 0x16d_53fc)];
/// The half press's own table: entries by kind and program, two bytes each.
const OWN_ENTRIES: (u32, u32) = (0x171_7d54 + 344, 0x171_7d54 + 402);
const FRAME_MODE: u32 = 0x146_0570;
/// Frames in a row that were brighter, and darker, than `0x3d00`'s bounds.
const CHANGED_FRAMES: u32 = 0x146_0708;
const CHIP_PLANES: u32 = 0x5ffc_0340;
/// The state's pointer to the selected areas' levels, and where `0x3d00` leaves them.
const SELECTED_LEVELS_AT: u32 = 0x146_0ac4;
const SELECTED_LEVELS: u32 = 0x5ffc_6340;
/// The selected areas' current history slot, then their number, at most 12.
const SELECTED_SLOT: u32 = 0x146_0c98;
const RESULTS: (u32, u32) = (0x16d_47a0, 0x16d_541c);

/// The debug ring, a copy of request bytes nothing reads, and answer bytes stock leaves as they were.
const UNLIKE: [(u32, u32); 5] = [(0x5ffc_6354, 0x5ffd_3584), (0x10e_3858, 0x10e_385c), (0x16d_423a, 0x16d_423c), (0x16d_4240, 0x16d_4244), (0x16d_4248, 0x16d_4250)];
const MEASUREMENT: Message = Message {
    site: "3d00",
    entry: 0xf7448c,
    extent: (0xf7448c, 0xf76414),
    pieces: &[0x146_00f0, 0x146_0558, SELECTION, STATISTICS, 0x5ffc_0140, 0x5ffc_1140, 0x5ffc_2140, 0x5ffc_3140, 0x5ffc_4140, 0x5ffc_5140, 0x5ffc_6140,
        0x10e_3850, LENS, LENS + 0x1000, LENS + 0x2000, LENS + 0x3000, LENS + 0x4000, LENS_TABLE, COLOURS],
    ends: &[0x146_0558, 0x16d_4200, 0x16d_5200, 0x10e_3850, 0x5ffc_0140, 0x5ffc_1140, 0x5ffc_2140, 0x5ffc_3140, 0x5ffc_4140, 0x5ffc_5140, 0x5ffc_6140],
    compared: &[(0x146_00f0, 0x146_0e68), (0x16d_4200, 0x16d_5420), (0x10e_3850, 0x10e_385c), (0x171_7768, 0x171_7770), (0x5ffc_0000, 0x5ffc_7000)],
    unlike: &UNLIKE,
    unset: None,
    dropped: Some(0xfa7ecc),
    callback: REQUEST + 0xa8,
    streams: 400,
    stream: measurements,
};

const BALANCE: Message = Message {
    site: "3d02",
    entry: 0xfe6cdc,
    extent: (0xfe6cdc, 0xfe7300),
    pieces: &[0x146_00f0, 0x16e_f820, SUMS, AREAS, LENS, LENS + 0x1000, LENS + 0x2000, LENS + 0x3000, LENS + 0x4000, LENS_TABLE, COLOURS],
    ends: &[0x16e_f820],
    compared: &[(0x146_00f0, 0x146_01e4), (0x16e_f820, 0x16f_07cc), (SUMS, SUMS + 0x1000), (AREAS, AREAS + 0x80)],
    // A copy of the received message nothing reads.
    unlike: &[(0x146_01e4, 0x146_02d8)],
    unset: None,
    dropped: Some(0xf49c58),
    callback: REQUEST + 0x7c,
    streams: 400,
    stream: balances,
};

/// The lens's data in the configuration bank.
const LENS: u32 = BANK + 0x3e_0000;
const LENS_TABLE: u32 = BANK + 0x3f_2400;
/// The first stream of `0x3d01` with a field that no recording varies: such a stream can stop stock, and memory stays as it left it.
const ODD_STREAMS: u64 = 240;
/// The number of live exposure times; by frame time the first and the last one, each twice; their levels. Recordings have one.
const TIME_COUNT: u32 = LENS + 0xf82;
const FIRST_TIMES: [u32; 2] = [LENS + 0x22c8, LENS + 0x47c6];
const LAST_TIMES: [u32; 2] = [LENS + 0x232d, LENS + 0x4761];
/// White balance coefficients that image 4 computes at the start.
const COLOURS: u32 = 0x94_0b00;
const CONTRAST: Message = Message {
    site: "3d01",
    entry: 0xf7aa88,
    extent: (0xf7aa88, 0xf7e364),
    pieces: &[0x146_00f0, 0x146_0300, 0x146_1300, 0x146_2300, 0x10e_3850, 0x16c_c900, 0x16c_d900, 0x16c_e900, 0x16c_f900, 0x16d_0900, 0x16d_1900, 0x16d_2900, 0x16d_3900, 0x16d_4900, 0x16d_8700, 0x171_7b80,
        0x5ffc_0000, 0x5ffc_1000, 0x5ffc_2000, 0x5ffc_3000, 0x5ffc_4000, 0x5ffc_5000, 0x5ffc_6000, LENS, LENS + 0x1000, LENS + 0x2000, LENS + 0x3000, LENS + 0x4000, LENS_TABLE, 0x91_4db8],
    ends: &[0x146_0300, 0x146_1300, 0x146_2300, 0x10e_3850, 0x16c_c900, 0x16c_d900, 0x16c_e900, 0x16c_f900, 0x16d_0900, 0x16d_1900, 0x16d_2900, 0x16d_3900, 0x16d_4900, 0x16d_8700],
    compared: &[(0x146_00f0, 0x146_01e4), (0x146_0300, 0x146_2600), (0x10e_3850, 0x10e_385c), (0x16c_c900, 0x16d_5600), (0x16d_8700, 0x16d_8720), (0x5ffc_6340, 0x5ffd_3580)],
    unlike: &[],
    unset: Some((without_profile, &[(0x16d_54a4, 0x16d_54a8), (0x16d_551c, 0x16d_5520)])),
    dropped: None,
    callback: REQUEST + 0xe4,
    streams: ODD_STREAMS + 60,
    stream: evaluations,
};

/// Core 0's calculation task receives here.
const RECEIVED: u32 = 0x16c_2374;
const FLICKER: Message = Message {
    site: "3c0c",
    entry: 0xf49384,
    extent: (0xf7e624, 0xf7fb04),
    pieces: &[RECEIVED, 0x16d_5554, 0x16d_5800, 0x16d_5c00, STATISTICS],
    ends: &[0x16d_5554, 0x16d_5800, 0x16d_5c00],
    compared: &[(0x16d_5554, 0x16d_6058)],
    unlike: &[],
    unset: None,
    dropped: None,
    callback: RECEIVED + 0x58,
    streams: 0,
    stream: |_, _, _, _, _| Ok(true),
};

const FLOOR: Message = Message {
    site: "3c0e",
    entry: 0xf4977c,
    extent: (0xfb1ee4, 0xfb236c),
    pieces: &[RECEIVED, 0x5ffb_6120, LENS + 0x4000],
    ends: &[RECEIVED],
    compared: &[(RECEIVED, RECEIVED + 252)],
    unlike: &[],
    unset: None,
    dropped: None,
    callback: RECEIVED + 0xc,
    streams: 0,
    stream: |_, _, _, _, _| Ok(true),
};

struct Dice(u64);
impl Dice {
    fn word(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }
    fn below(&mut self, end: u32) -> u32 { self.word() % end }
    fn once_in(&mut self, chances: u32) -> bool { self.below(chances) == 0 }
    fn of<T: Copy>(&mut self, choices: &[T]) -> T { choices[self.below(choices.len() as u32) as usize] }
    fn around(&mut self, middle: i32, reach: u32) -> i16 { (middle + self.below(2 * reach + 1) as i32 - reach as i32) as i16 }
}

#[derive(Default)]
struct Seen { written: BTreeSet<(u32, u32)>, executed: BTreeSet<u32>, lowest: u32, instructions: u64, longest: u64, supplied: Vec<(u32, u32)>, own: BTreeSet<u32>, unsupplied: BTreeMap<u32, u32>, settings: BTreeSet<u32>, stops: BTreeMap<u32, u32> }
struct Context { cpu: *const dyn Cpu, seen: UnsafeCell<Seen> }
/// The CPU drops first: its hooks and mapping point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, context: Box<Context>, _ram: Backing, stop: u32 }

unsafe fn instruction(address: u64, _: u32, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let seen = unsafe { &mut *context.seen.get() };
    seen.executed.insert(address as u32);
    seen.instructions += 1;
    let mut bytes = [0; 4];
    if unsafe { &*context.cpu }.read_register(arm::CORE[13], &mut bytes).is_ok() { seen.lowest = seen.lowest.min(u32::from_le_bytes(bytes)); }
}
fn physical(address: u32) -> u32 { if (ALIAS..ALIAS + RAM_BYTES as u32).contains(&address) { address - ALIAS } else { address } }
unsafe fn store(_: Access, address: u64, _: i32, _: i64, data: *mut c_void) {
    let seen = unsafe { &mut *(*data.cast::<Context>()).seen.get() };
    let from = physical(address as u32) & !63;
    seen.written.insert((from, from + 64));
}

/// The variables of image 4, and the RAM past the images. A load elsewhere finds what the camera's flash holds.
const DATA: [(u32, u32); 2] = [(0x89_ec00, 0xac_a400), (0x10e_0000, STUBS)];
unsafe fn trace(access: Access, address: u64, bytes: i32, _: i64, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let seen = unsafe { &mut *context.seen.get() };
    let words = (physical(address as u32) & !3..physical(address as u32) + bytes as u32).step_by(4);
    if access == Access::Write { return seen.own.extend(words); }
    for word in words {
        if (BANK..BANK + 0x40_0000).contains(&word) { seen.settings.insert(word); }
        if word != BANK_WORD && DATA.iter().any(|(from, to)| (*from..*to).contains(&word)) && !seen.own.contains(&word) && !seen.supplied.iter().any(|(from, to)| (*from..*to).contains(&word)) {
            let mut pc = [0; 4];
            if unsafe { &*context.cpu }.read_register(arm::PC, &mut pc).is_ok() { seen.unsupplied.entry(word).or_insert(u32::from_le_bytes(pc)); }
        }
    }
}

/// A stub that appends its first two arguments and its number to the log and answers with a value no caller may use.
fn recorder(number: u32) -> [u32; 13] {
    [0xe59f2024, 0xe592c000, 0xe082300c, 0xe5830010, 0xe5831014, 0xe59f0014, 0xe5830018, 0xe28cc010, 0xe582c000, 0xe3e000a5, 0xe12fff1e, LOG, number]
}

struct Images<'a> { message: &'static Message, parent: &'a [u8], configuration: &'a [u8], unit: &'a Elf, stop: u32 }
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role { Stock, Owned }
#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }

#[derive(Clone, PartialEq, Eq)]
struct Left { returned: bool, calls: Vec<[u32; 3]>, memory: Vec<Vec<u8>> }

impl Guest {
    fn open(images: &Images<'_>, role: Role, mutation: Option<Mutation>, observed: bool) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, u64::from(ALIAS)] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(CHIP_RAM.0), CHIP_RAM.1, 3)?;
        cpu.map_zeroed(u64::from(STUBS), 0x10000, 7)?;
        let context = Box::new(Context { cpu: &raw const *cpu, seen: UnsafeCell::new(Seen { lowest: STACK, ..Seen::default() }) });
        let guest = Self { cpu, context, _ram: ram, stop: if role == Role::Stock { images.stop } else { END } };
        guest.bytes(0, images.parent)?;
        guest.put(BANK_WORD, &[BANK | ALIAS])?;
        let (from, to) = images.message.extent;
        if role == Role::Owned {
            guest.put(from, &vec![UNDEFINED; ((to - from) / 4) as usize])?;
            for (address, bytes) in &images.unit.sections { guest.bytes(*address, bytes)?; }
        } else {
            if let Some(dropped) = images.message.dropped { guest.put(dropped, &[0xe12fff1e])?; }
        }
        if let Some(mutation) = mutation { guest.put(mutation.address, &[mutation.word])?; }
        guest.put(CALLBACK, &recorder(CALLBACK))?;
        for (entry, stub) in RECORDED.into_iter().zip((STUBS + 0x40..).step_by(0x40)) {
            guest.put(stub, &recorder(entry))?;
            // `ldr pc, [pc, #-4]`
            guest.put(entry, &[0xe51ff004, stub])?;
        }
        guest.put(END, &[0xeafffffe])?;
        if observed {
            let data: *mut c_void = (&raw const *guest.context).cast_mut().cast();
            unsafe { guest.cpu.install_hooks(&[Hook::Instruction { callback: instruction, data, range: HookRange::All }, Hook::Memory { callback: store, data, read: false, write: true, range: HookRange::All }])? };
        }
        Ok(guest)
    }
    fn bytes(&self, address: u32, bytes: &[u8]) -> Result<()> { Ok(self.cpu.write_memory(u64::from(address), bytes)?) }
    fn put(&self, address: u32, words: &[u32]) -> Result<()> { self.bytes(address, &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>()) }
    fn get(&self, address: u32, bytes: usize) -> Result<Vec<u8>> {
        let mut held = vec![0; bytes];
        self.cpu.read_memory(u64::from(address), &mut held)?;
        Ok(held)
    }
    fn load(&self, message: &Message, call: &[Vec<u8>]) -> Result<()> { message.pieces.iter().zip(call).try_for_each(|(address, bytes)| self.bytes(*address, bytes)) }

    fn call(&self, message: &Message) -> Result<Left> {
        self.put(LOG, &[0; 0x400])?;
        self.bytes(STACK - 0x800, &[0x5a; 0x800])?;
        for (from, to) in message.unlike { self.bytes(*from, &vec![0; (to - from) as usize])?; }
        unsafe { (*self.context.seen.get()).instructions = 0; }
        self.cpu.write_register(arm::CPSR, &0x13u32.to_le_bytes())?;
        for (register, value) in [(13, STACK), (14, END)] { self.cpu.write_register(arm::CORE[register], &value.to_le_bytes())?; }
        let exit = self.cpu.run(Run { begin: u64::from(message.entry), until: Some(u64::from(self.stop)), watchdog_us: 0, instructions: Some(LIMIT) });
        let seen = unsafe { &mut *self.context.seen.get() };
        seen.longest = seen.longest.max(seen.instructions);
        let mut pc = [0; 4];
        self.cpu.read_register(arm::PC, &mut pc)?;
        if u32::from_le_bytes(pc) != self.stop { *seen.stops.entry(u32::from_le_bytes(pc)).or_default() += 1; }
        let unset = match message.unset { Some((applies, words)) if applies(self)? => words, _ => &[] };
        let memory = message.compared.iter().map(|(from, to)| {
            let mut bytes = self.get(*from, (to - from) as usize)?;
            for (unlike, end) in message.unlike.iter().chain(unset) { for address in (*unlike).max(*from)..(*end).min(*to) { bytes[(address - from) as usize] = 0; } }
            Ok(bytes)
        }).collect::<Result<_>>()?;
        let log = self.get(LOG, 0x1000)?;
        let word = |at: usize| u32::from_le_bytes(log[at..at + 4].try_into().unwrap());
        let calls = (0..word(0) as usize / 16).take(200).map(|entry| [0x18, 0x10, 0x14].map(|at| word(16 * entry + at))).collect();
        Ok(Left { returned: exit.is_ok() && u32::from_le_bytes(pc) == self.stop, calls, memory })
    }
}

/// `0xf7a4c8` for a movie: its branch at `0xf7a69c` leaves the level and the last word unset that it hands to `0xf738b8`.
fn without_profile(guest: &Guest) -> Result<bool> {
    let request = guest.get(REQUEST, 0xe4)?;
    Ok(request[0x30..0x34] != [0; 4] && request[0xb8..0xbc] != [1, 0, 0, 0] && request[0xdc] != 1)
}

/// Runs the cases and hands each call's result to `take`, which ends the run by answering false.
type Take<'a> = &'a mut dyn FnMut(String, Left) -> bool;
/// Runs a seed's made-up calls and answers false when `take` ends the run.
type Stream = fn(&Guest, &Images<'_>, &mut Dice, u64, Take<'_>) -> Result<bool>;

const CALLS: u32 = 5;

/// Configuration the measurement reads: change keys, limits, weights, and the owner's areas.
const KEYS: [(u32, u32); 5] = [(0x6399, 0x639e), (0x6423, 0x6499), (0x6499, 0x6540), (0x7c62, 0x7c72), (0x4a07, 0x4a08)];

/// 0 at `0x8e40` takes the white balance weights from the configuration, 1 from `COLOURS`.
fn colours(guest: &Guest, dice: &mut Dice) -> Result<()> {
    guest.bytes(BANK + 0x8e40, &[dice.below(2) as u8])?;
    if dice.once_in(2) { guest.bytes(COLOURS, &(0..256).flat_map(|_| (100 + dice.below(500) as u16).to_le_bytes()).collect::<Vec<_>>())?; }
    Ok(())
}

/// A stream's configuration, the owner's areas and their statistics.
fn surroundings(guest: &Guest, images: &Images<'_>, dice: &mut Dice) -> Result<()> {
    colours(guest, dice)?;
    for (from, to) in KEYS { guest.bytes(BANK + from, &images.configuration[from as usize..to as usize])?; }
    if dice.once_in(2) {
        for (from, to) in KEYS { guest.bytes(BANK + from, &(from..to).map(|_| dice.below(40) as u8).collect::<Vec<_>>())?; }
        guest.bytes(BANK + 0x6497, &[(-(dice.below(60) as i32)) as u8, dice.below(128) as u8])?;
        guest.bytes(BANK + 0x4a07, &[u8::from(!dice.once_in(4))])?;
    }
    let count = if dice.once_in(2) { 0 } else { dice.below(11) };
    let any = dice.of(&[0, 1, 1, 1]);
    guest.put(SELECTION, &[any, count])?;
    guest.put(SELECTION + 0x430, &(0..10).map(|_| dice.below(4)).collect::<Vec<_>>())?;
    guest.put(SELECTION + 0x458, &[dice.below(15)])?;
    guest.put(SELECTION + 0x45c, &(0..20).map(|_| 8 + dice.below(200)).collect::<Vec<_>>())?;
    guest.put(SELECTION + 0x4ac, &[SELECTED_STATISTICS, 320])?;
    let areas: Vec<u32> = (0..10).flat_map(|_| {
        let bits = 8 + dice.below(37);
        [0; 4].map(|_| (u64::from(dice.word()) << 32 | u64::from(dice.word())) >> (64 - bits)).into_iter().flat_map(|sum| [sum as u32, (sum >> 32) as u32]).collect::<Vec<_>>()
    }).collect();
    guest.put(SELECTED_STATISTICS, &areas)
}

fn request(dice: &mut Dice, first: bool) -> [u8; 0xac] {
    let mut bytes = [0; 0xac];
    let mut set = |at: usize, value: &[u8]| bytes[at..at + value.len()].copy_from_slice(value);
    let word = |value: u32| value.to_le_bytes();
    let half = |value: i16| value.to_le_bytes();
    for at in (0..0xac).step_by(4) { set(at, &word(dice.word())); }
    set(0x00, &word(dice.of(&[45, 0, 1, 6, 13, 20, 33, 47])));
    set(0x04, &half(dice.below(4) as i16));
    set(0x08, &word(dice.of(&[45, 0, 2, 7, 14, 21, 34])));
    set(0x0c, &word(if first { dice.of(&[1, 1, 1, 2]) } else if dice.once_in(8) { dice.of(&[1, 2]) } else { 0 }));
    set(0x10, &word(if first { 1 } else { dice.of(&[1, 1, 1, 0, 2]) }));
    set(0x14, &word(dice.of(&[0, 1, 1, 2])));
    set(0x18, &word(dice.of(&[0, 2, 3, 4, 5, 6, 15, 16, 17, 19, 22, 23, 24, 25, 26, 27])));
    set(0x1c, &half(dice.around(500, 300)));
    set(0x20, &word(dice.below(3)));
    set(0x24, &half(dice.around(0, 400)));
    set(0x30, &word(dice.below(8)));
    set(0x40, &word(dice.of(&[48, 24, 96, 60])));
    set(0x44, &word(dice.of(&[153, 76, 50, 102])));
    set(0x5c, &word(STATISTICS));
    set(0x64, &word(4096));
    set(0x6c, &[dice.of(&[2, 0, 1, 3, 4, 7, 11])]);
    set(0x74, &word(dice.below(20)));
    set(0x7c, &word(dice.of(&[0, 0, 1, 2])));
    set(0x80, &half(dice.around(0, 200)));
    set(0x82, &half(dice.around(0, 200)));
    set(0x84, &half(if dice.once_in(2) { 0 } else { dice.around(100, 300) }));
    set(0x86, &half(if dice.once_in(2) { 0 } else { dice.around(100, 300) }));
    for at in (0x88..0x94).step_by(2) { set(at, &half(200 + dice.below(400) as i16)); }
    for at in [0x94, 0x98, 0x9c] { set(at, &word(dice.of(&[0, 1, 2]))); }
    for at in [0xa0, 0xa4] { set(at, &word(dice.below(14))); }
    set(0xa8, &word(if dice.once_in(12) { 0 } else { CALLBACK }));
    bytes
}

fn measurements(guest: &Guest, images: &Images<'_>, dice: &mut Dice, seed: u64, take: Take<'_>) -> Result<bool> {
    surroundings(guest, images, dice)?;
    // What a start clears: the histories from their first row on, and `0x3d01`'s results.
    guest.bytes(HISTORIES.0, &(HISTORIES.0..HISTORIES.1).map(|_| dice.word() as u8).collect::<Vec<_>>())?;
    guest.bytes(SELECTED_SLOT, &[0, dice.below(13) as u8])?;
    guest.bytes(RESULTS.0, &(RESULTS.0..RESULTS.1).map(|_| dice.word() as u8).collect::<Vec<_>>())?;
    for call in 0..CALLS {
        guest.bytes(REQUEST, &request(dice, call == 0))?;
        // What the message writes in every call, mostly with the same value.
        guest.bytes(MEASUREMENT_ANSWER, &(0..0x50).map(|_| dice.word() as u8).collect::<Vec<_>>())?;
        guest.put(AREA_ADDRESSES, &[dice.word(), dice.word()])?;
        guest.put(GAINS, &[dice.word(), dice.word()])?;
        if !dice.once_in(4) { statistics(guest, STATISTICS, dice)?; }
        if !take(format!("stream {seed}, call {call}"), guest.call(images.message)?) { return Ok(false); }
    }
    Ok(true)
}

fn statistics(guest: &Guest, address: u32, dice: &mut Dice) -> Result<()> {
    let bits = 4 + dice.below(24);
    let scale = 1 + dice.below(1 << bits);
    guest.put(address, &(0..1024).map(|_| if dice.once_in(100) { 0 } else { dice.word() % scale }).collect::<Vec<_>>())
}

/// The rows of stock's program table.
const PROGRAMS: u32 = 213;

/// A recorded call with other request fields, histories and planes, and with a made-up block of faces: the emulator
/// shows none.
fn evaluations(guest: &Guest, images: &Images<'_>, dice: &mut Dice, seed: u64, take: Take<'_>) -> Result<bool> {
    guest.bytes(BANK + 0x6394, &[dice.word() as u8])?;
    let settings = guest.get(BANK + COLOUR_WEIGHTS.0, (COLOUR_WEIGHTS.1 - COLOUR_WEIGHTS.0) as usize)?;
    if dice.once_in(3) { for (from, to) in KEYS { guest.bytes(BANK + from, &(from..to).map(|_| dice.below(40) as u8).collect::<Vec<_>>())?; } }
    guest.bytes(BANK + COLOUR_WEIGHTS.0, &settings)?;
    guest.put(CONTRAST.callback, &[if dice.once_in(12) { 0 } else { CALLBACK }])?;
    guest.bytes(BANK + HIGHLIGHT_KEYS.0, &(HIGHLIGHT_KEYS.0..HIGHLIGHT_KEYS.1).map(|_| dice.below(30) as u8).collect::<Vec<_>>())?;
    guest.bytes(OWN_ENTRIES.0, &(OWN_ENTRIES.0..OWN_ENTRIES.1).map(|at| dice.below(if at % 2 == 0 { 8 } else { 3 }) as u8).collect::<Vec<_>>())?;
    let recorded = guest.get(REQUEST, 0xe4)?;
    let (middle, reach) = (dice.below(700) as i32 - 400, dice.of(&[5, 60, 300]));
    // Within the measured range: stock's colour table has no end check.
    let levels = |dice: &mut Dice, count: u32| (0..count).flat_map(|_| dice.around(middle, reach).clamp(-350, 250).to_le_bytes()).collect::<Vec<_>>();
    guest.bytes(CHIP_PLANES, &levels(dice, 4 * 12 * 256))?;
    guest.bytes(HISTORIES.0, &levels(dice, 12 * 14))?;
    let slots = if dice.once_in(12) { 0 } else { 1 + dice.below(12) };
    guest.bytes(HISTORY_SLOT, &[dice.below(slots.max(1)) as u8, slots as u8])?;
    let selected_slots = 1 + dice.below(12);
    guest.bytes(SELECTED_SLOT, &[dice.below(selected_slots) as u8, selected_slots as u8])?;
    guest.bytes(SELECTED_SLOT + 2, &levels(dice, 12))?;
    guest.put(SELECTION, &[dice.below(2), dice.below(11)])?;
    guest.put(SELECTED_LEVELS_AT, &[SELECTED_LEVELS])?;
    guest.bytes(SELECTED_LEVELS, &levels(dice, 10))?;
    for profile in [0x171_7b80, 0x171_7f78] {
        guest.put(profile + 0x78, &[u32::from(dice.once_in(3))])?;
        guest.put(profile + 0xa8 + 0x28, &[dice.below(2)])?;
    }
    guest.put(FRAME_MODE, &[dice.below(31)])?;
    if !dice.once_in(4) {
        guest.bytes(TIME_COUNT, &[EXPOSURE_TIMES as u8])?;
        let step = dice.of(&[20, 33, 50]);
        for frame in 0..3 {
            let first = dice.below(8);
            let last = first + dice.below(EXPOSURE_TIMES - first);
            for (tables, time) in [(FIRST_TIMES, first), (LAST_TIMES, last)] { for table in tables { guest.bytes(table + frame, &[time as u8])?; } }
            let base = dice.around(-200, 200);
            guest.bytes(LENS_TABLE + 2 * EXPOSURE_TIMES * frame, &(0..EXPOSURE_TIMES as i16).flat_map(|time| (base + step * time).to_le_bytes()).collect::<Vec<_>>())?;
        }
    }
    // Not the three words that hold addresses.
    let odd = (seed >= ODD_STREAMS).then(|| (4 * dice.below(0xbc / 4) as usize, dice.below(4)));
    // What picks the areas' weights and the entry's kind; the recordings hold one value of each.
    let (weights, kind) = (dice.of(&[0, 0, 2, 1, 13]), [dice.below(4), dice.below(4), dice.below(6), dice.below(4)]);
    let recorded_weights = dice.once_in(3);
    if dice.once_in(2) { guest.bytes(BANK + MODE_WEIGHTS.0, &(0..(MODE_WEIGHTS.1 - MODE_WEIGHTS.0) / 2).flat_map(|_| (dice.below(60) as i16 - 20).to_le_bytes()).collect::<Vec<_>>())?; }
    let off = guest.get(BANK + MODE_WEIGHTS_OFF, 1)?;
    guest.bytes(BANK + MODE_WEIGHTS_OFF, &[if dice.once_in(2) { 0 } else { off[0] }])?;
    for call in 0..CALLS {
        let mut request = recorded.clone();
        let mut set = |at: usize, value: &[u8]| request[at..at + value.len()].copy_from_slice(value);
        let (word, half) = (|value: u32| value.to_le_bytes(), |value: i16| value.to_le_bytes());
        if let Some((field, small)) = odd { set(field, &word(small)); }
        let unheld = dice.once_in(4);
        set(0x00, &word(u32::from(call == 0 || unheld || dice.once_in(4))));
        set(0x04, &word(dice.of(&[0, 11, 44, 45, 46, 47, 54, 56])));
        if !recorded_weights {
            set(0xb4, &word(weights));
            for (at, value) in [0x14, 0x18, 0x74, 0x78].into_iter().zip(kind) { set(at, &word(value)); }
        }
        // Every recorded call has time 0 in all of these.
        for at in [0x34, 0x44, 0xe0] {
            let times = if dice.once_in(4) { 2 * EXPOSURE_TIMES } else { EXPOSURE_TIMES };
            set(at, &word(dice.below(times)));
        }
        set(0xc8, &word(dice.of(&[0, 0, 1, 2])));
        set(0xcc, &word(dice.of(&[0, 0, 1, 2])));
        set(0x6c, &half(dice.of(&[0, 600, 200, 1200])));
        set(0x1c, &word(dice.of(&[0, 0, 1, 2])));
        set(0x28, &half(dice.of(&[0, 0, -100, 100])));
        set(0x5a, &[dice.below(4) as u8]);
        set(0x8c, &word(dice.of(&[0, 0, 1, 2])));
        set(0xdd, &[dice.below(5) as u8]);
        set(0x26, &half(dice.of(&[0, 0, 33, 67, 100, 133, 167, 200, -33, -67, -100, -133, -167, -200, 300, -300])));
        set(0x30, &word(u32::from(dice.once_in(5))));
        set(0x38, &half(dice.around(100, 500)));
        set(0x3a, &half(dice.below(4) as i16));
        set(0x3c, &half(dice.of(&[20, 0, 50])));
        set(0x3e, &half(dice.of(&[200, 100, 30])));
        set(0x40, &[dice.of(&[100, 50, 25])]);
        set(0x4c, &word(dice.of(&[3, 2, 1, 4])));
        set(0x54, &half(dice.around(0, 200)));
        set(0x56, &half(if dice.once_in(2) { 0 } else { dice.around(0, 200) }));
        set(0x58, &half(dice.of(&[0, 0, 100, 200])));
        set(0x60, &word(dice.below(2)));
        set(0x68, &word(dice.below(31)));
        set(0x80, &word(u32::from(dice.once_in(6))));
        set(0x84, &half(dice.around(0, 100)));
        set(0x88, &word(u32::from(dice.once_in(3))));
        set(0x94, &word(u32::from(dice.once_in(4))));
        set(0xb0, &word(if dice.once_in(2) { dice.of(&[0, 76, 147]) } else { dice.below(PROGRAMS) }));
        for at in [0xb8, 0xd4] { set(at, &word(dice.below(2))); }
        let pressed = dice.once_in(3);
        set(0xdc, &[u8::from(pressed)]);
        // A half press brings its profile, that one's adjustment and the table of its own.
        if pressed { for (at, address) in [(0xbc, 0x4171_7b80), (0xc0, 0x4171_7c28), (0xc4, 0x4171_7d54)] { set(at, &word(address)); } }
        if dice.once_in(3) { guest.put(SELECTION, &[dice.below(2), dice.below(11)])?; }
        guest.bytes(REQUEST, &request)?;
        guest.bytes(CHANGED_FRAMES, &[dice.below(4) as u8, 0, dice.below(4) as u8, 0])?;
        for (address, bytes) in [(EVALUATION_ANSWER, 0x114), (ENTRIES, 0x58)] { guest.bytes(address, &(0..bytes).map(|_| dice.word() as u8).collect::<Vec<_>>())?; }
        for (from, to) in EVALUATED { guest.bytes(from, &(from..to).map(|_| dice.word() as u8).collect::<Vec<_>>())?; }
        // How often it searched, and whether either end held it.
        guest.put(EVALUATION_ANSWER + 0xac, &[u32::from(dice.once_in(3))])?;
        guest.put(EVALUATION_ANSWER + 0xd4, &[u32::from(dice.once_in(5)), u32::from(dice.once_in(5))])?;
        if dice.once_in(3) { guest.put(EVALUATION_BOUNDS, &[dice.below(2), dice.below(EXPOSURE_TIMES), dice.below(EXPOSURE_TIMES)])?; }
        if unheld {
            guest.put(EVALUATION_ANSWER + 0xac, &[0])?;
            guest.put(EVALUATION_ANSWER + 0xd4, &[0, 0])?;
            guest.put(EVALUATION_BOUNDS, &[0])?;
        }
        if !take(format!("stream {seed}, call {call}"), guest.call(images.message)?) { return Ok(false); }
        if dice.once_in(4) {
            request[..4].fill(0);
            request[0x3c..0x3e].copy_from_slice(&3000i16.to_le_bytes());
            guest.bytes(REQUEST, &request)?;
            if !take(format!("stream {seed}, call {call} again"), guest.call(images.message)?) { return Ok(false); }
        }
    }
    Ok(true)
}

fn balances(guest: &Guest, images: &Images<'_>, dice: &mut Dice, seed: u64, take: Take<'_>) -> Result<bool> {
    let mut request = [0u8; 0x80];
    let mut set = |at: usize, value: &[u8]| request[at..at + value.len()].copy_from_slice(value);
    for at in (0..0x80).step_by(4) { set(at, &dice.word().to_le_bytes()); }
    let half = |value: i16| value.to_le_bytes();
    let words = [(0x00, u32::from(!dice.once_in(20))), (0x0c, dice.of(&[45, 0, 1, 6, 13, 20, 33, 47])), (0x1c, dice.below(20)), (0x24, dice.below(EXPOSURE_TIMES)), (0x2c, dice.below(20)), (0x30, dice.below(3)),
        (0x34, dice.of(&[48, 24, 96])), (0x38, dice.of(&[153, 76, 102])), (0x3c, dice.of(&[48, 24, 96])), (0x40, dice.of(&[153, 76, 102])),
        (0x58, SUMS), (0x64, 100 + dice.below(60)), (0x68, dice.of(&[0, 1, 2])), (0x74, AREAS), (0x7c, if dice.once_in(12) { 0 } else { CALLBACK })];
    for (at, value) in words { set(at, &value.to_le_bytes()); }
    set(0x28, &half(dice.around(0, 200)));
    set(0x2a, &half(if dice.once_in(2) { 0 } else { dice.around(100, 300) }));
    set(0x48, &half(dice.of(&[256, 256, 64, 1, 0])));
    for at in [0x70, 0x72] { set(at, &half(dice.around(0, 300))); }
    let (bits, tint) = (8 + dice.below(18), [0; 3].map(|_| 40 + dice.below(120)));
    let cells: Vec<u32> = (0..256).map(|_| if dice.once_in(100) { 0 } else { (1 << bits) + dice.below(1 << bits) }).collect();
    let sums: Vec<u32> = [0, 1, 2, 1].into_iter().flat_map(|colour| cells.iter().map(move |cell| (u64::from(*cell) * u64::from(tint[colour]) / 100) as u32)).collect();
    guest.put(SUMS, &sums)?;
    let middle = dice.below(1400) as i32 - 200;
    let areas: Vec<u8> = (0..64).flat_map(|_| dice.around(middle, 250).to_le_bytes()).collect();
    guest.bytes(AREAS, &areas)?;
    guest.bytes(BANK + 0x8067, &[dice.below(2) as u8])?;
    colours(guest, dice)?;
    guest.bytes(BALANCE_STATE + SETTINGS.0, &(SETTINGS.0..SETTINGS.1).map(|_| dice.word() as u8).collect::<Vec<_>>())?;
    for step in [1, 2, 3, dice.below(6) as u8] {
        request[4] = step;
        guest.bytes(REQUEST, &request)?;
        if !take(format!("stream {seed}, step {step}"), guest.call(images.message)?) { return Ok(false); }
    }
    Ok(true)
}

fn cases(guest: &Guest, images: &Images<'_>, recorded: &[Vec<Vec<u8>>], take: Take<'_>) -> Result<()> {
    let message = images.message;
    guest.bytes(BANK, images.configuration)?;
    for (index, call) in recorded.iter().enumerate() {
        guest.load(message, call)?;
        guest.put(message.callback, &[CALLBACK])?;
        if !take(format!("recorded call {index}"), guest.call(message)?) { return Ok(()); }
    }
    for seed in 0..message.streams {
        let mut dice = Dice(0x9e37_79b9_7f4a_7c15 ^ seed.wrapping_add(1).wrapping_mul(0x2545_f491_4f6c_dd1d));
        guest.load(message, &recorded[dice.below(recorded.len() as u32) as usize])?;
        if !(message.stream)(guest, images, &mut dice, seed, &mut *take)? { return Ok(()); }
    }
    Ok(())
}

#[derive(Serialize)]
struct Difference { name: String, fields: Vec<&'static str>, first: Vec<u32>, values: Vec<[u8; 2]>, calls: Option<[Vec<[u32; 3]>; 2]> }

fn difference(message: &Message, name: String, stock: &Left, owned: &Left) -> Option<Difference> {
    let fields: Vec<_> = [("returned", stock.returned == owned.returned), ("calls", stock.calls == owned.calls), ("memory", stock.memory == owned.memory)]
        .into_iter().filter(|(_, same)| !same).map(|(field, _)| field).collect();
    let unequal: Vec<(u32, [u8; 2])> = message.compared.iter().zip(stock.memory.iter().zip(&owned.memory)).flat_map(|((from, _), (stock, owned))|
        stock.iter().zip(owned).enumerate().filter(|(_, (stock, owned))| stock != owned).map(move |(at, (stock, owned))| (from + at as u32, [*stock, *owned]))).take(12).collect();
    let (first, values) = unequal.into_iter().unzip();
    let calls = (stock.calls != owned.calls).then(|| [stock.calls.clone(), owned.calls.clone()]);
    (!fields.is_empty()).then_some(Difference { name, fields, first, values, calls })
}

#[derive(Deserialize)]
struct Recording { sites: Vec<(IgnoredAny, IgnoredAny, String, IgnoredAny, IgnoredAny, Vec<String>, IgnoredAny)> }

fn recorded(name: &str, pieces: usize, path: &PathBuf) -> Result<Vec<Vec<Vec<u8>>>> {
    let recording: Recording = serde_json::from_slice(&read(path)?).map_err(|error| error.to_string())?;
    let decode = |text: &String| (0..text.len() / 2).map(|at| u8::from_str_radix(&text[2 * at..2 * at + 2], 16).map_err(|error| error.to_string())).collect::<Result<Vec<u8>>>();
    recording.sites.iter().filter(|site| site.2 == name && site.5.len() == pieces && site.5.iter().all(|piece| !piece.is_empty()))
        .map(|site| site.5.iter().map(decode).collect()).collect()
}

fn recorded_ends(message: &Message, path: &PathBuf) -> Result<Vec<Vec<Vec<u8>>>> { recorded(&format!("{}-end", message.site), message.ends.len(), path) }

#[derive(Serialize)]
struct Report { parent: String, configuration: String, unit: String, recorded: usize, calls: usize, stopped: usize, stock_stops: BTreeMap<u32, u32>, differences: Vec<Difference>, strays: [Vec<(u32, u32)>; 2], stack: [u32; 2], most_instructions: [u64; 2], faults: usize, missed: Vec<(Fault, Mutation)>, unexecuted: Vec<u32>, stock_unexecuted: Vec<u32>, passed: bool }

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("message-replay: {error}"); ExitCode::from(2) }
    }
}

/// Runs stock alone on the recorded calls and prints each word it reads that neither the recording, the configuration nor
/// the call itself has set, with the first instruction that read it. Then each word that differs from the RAM recorded after
/// the call, and the code that ran.
fn inputs(arguments: &[PathBuf]) -> Result<bool> {
    let [name, parent, configuration, recordings @ ..] = arguments else { return Err(USAGE.into()) };
    let message = [&FLICKER, &FLOOR, &MEASUREMENT, &CONTRAST, &BALANCE].into_iter().find(|message| name.as_os_str() == message.site).ok_or(USAGE)?;
    let (parent, configuration) = (read(parent)?, read(configuration)?);
    let images = Images { message, parent: &parent, configuration: &configuration, unit: &Elf { sections: Vec::new(), symbols: BTreeMap::new() }, stop: END };
    let calls = recordings.iter().map(|path| recorded(message.site, message.pieces.len(), path)).collect::<Result<Vec<_>>>()?.concat();
    let ends = recordings.iter().map(|path| recorded_ends(message, path)).collect::<Result<Vec<_>>>()?.concat();
    if !ends.is_empty() && ends.len() != calls.len() { return Err(format!("{} calls, {} ends", calls.len(), ends.len())); }
    let guest = Guest::open(&images, Role::Stock, None, true)?;
    let data: *mut c_void = (&raw const *guest.context).cast_mut().cast();
    unsafe { guest.cpu.install_hooks(&[Hook::Memory { callback: trace, data, read: true, write: true, range: HookRange::All }])? };
    guest.bytes(BANK, &configuration)?;
    let (mut returned, mut unlike) = (0, BTreeMap::<u32, Vec<usize>>::new());
    let supplied = |word: u32| message.pieces.iter().zip(&calls[0]).any(|(at, bytes)| (*at..at + bytes.len() as u32).contains(&word));
    let own = |word: u32| message.callback == word || message.unlike.iter().any(|(from, to)| (*from..*to).contains(&word));
    for (index, call) in calls.iter().enumerate() {
        guest.load(message, call)?;
        guest.put(message.callback, &[CALLBACK])?;
        let seen = unsafe { &mut *guest.context.seen.get() };
        seen.own.clear();
        seen.supplied = message.pieces.iter().zip(call).map(|(at, bytes)| (*at, at + bytes.len() as u32)).chain([(BANK, BANK + configuration.len() as u32)]).collect();
        returned += usize::from(guest.call(message)?.returned);
        for (at, end) in message.ends.iter().zip(ends.get(index).into_iter().flatten()) {
            let left = guest.get(*at, end.len())?;
            for at in (0..end.len()).step_by(4).filter(|word| left[*word..word + 4] != end[*word..word + 4]).map(|word| at + word as u32) {
                if (supplied(at) || seen.own.contains(&at)) && !own(at) { unlike.entry(at).or_default().push(index); }
            }
        }
    }
    let seen = unsafe { &*guest.context.seen.get() };
    println!("{} calls, {returned} returned, stack {}, longest {}", calls.len(), STACK - seen.lowest, seen.longest);
    for (at, pc) in &seen.stops { println!("stopped at {at:#x}: {pc}"); }
    for (word, pc) in &seen.unsupplied { println!("{word:#x} read at {pc:#x}"); }
    println!("{} ends compared", ends.len());
    for (word, calls) in &unlike { println!("{word:#x} differs from the recording in {} calls: {:?}", calls.len(), &calls[..calls.len().min(12)]); }
    for (from, _) in seen.written.iter().filter(|(from, to)| *from < STUBS && !message.compared.iter().any(|(start, end)| from < end && to > start)) { println!("{from:#x} written, not compared"); }
    let ran: Vec<u32> = seen.executed.iter().copied().filter(|address| *address < STUBS).collect();
    println!("configuration read: {}", seen.settings.iter().map(|word| format!("{:x}", word - BANK)).collect::<Vec<_>>().join(" "));
    for run in ran.chunk_by(|address, next| *next == address + 4) { println!("ran {:#x} to {:#x}", run[0], run[run.len() - 1] + 4); }
    Ok(!calls.is_empty() && returned == calls.len() && seen.unsupplied.is_empty())
}

fn report() -> Result<bool> {
    let arguments: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if arguments.first().is_some_and(|verb| verb == "inputs") { return inputs(&arguments[1..]); }
    let [name, parent, image5, configuration, unit, output, recordings @ ..] = arguments.as_slice() else { return Err(USAGE.into()) };
    let name = name.to_str().ok_or(USAGE)?;
    // At STOP stock's part of the message ends; the owned one returns there.
    let (name, stop) = match name.split_once('@') {
        Some((name, stop)) => (name, u32::from_str_radix(stop, 16).map_err(|error| error.to_string())?),
        None => (name, END),
    };
    let message = [&FLICKER, &MEASUREMENT, &CONTRAST, &BALANCE].into_iter().find(|message| name == message.site).ok_or(USAGE)?;
    let (parent, image5, configuration, unit_bytes) = (read(parent)?, read(image5)?, read(configuration)?, read(unit)?);
    let (from, to) = message.extent;
    if parent.get(from as usize..to as usize) != image5.get((from - IMAGE5) as usize..(to - IMAGE5) as usize) { return Err(format!("the parent is not stock at {from:#x}")); }
    let unit = Elf::parse(&unit_bytes)?;
    if let Some((at, _)) = unit.sections.iter().find(|(at, bytes)| *at < from || at + bytes.len() as u32 > to) { return Err(format!("the unit leaves its extent at {at:#x}")); }
    let recorded: Vec<_> = recordings.iter().map(|path| recorded(message.site, message.pieces.len(), path)).collect::<Result<Vec<_>>>()?.concat();
    if recorded.is_empty() { return Err("no recorded call with its whole input".into()); }
    let images = Images { message, parent: &parent, configuration: &configuration, unit: &unit, stop };
    let mut stock = Vec::new();
    let guests = [Guest::open(&images, Role::Stock, None, true)?, Guest::open(&images, Role::Owned, None, true)?];
    cases(&guests[0], &images, &recorded, &mut |_, left| { stock.push(left); true })?;
    let (mut differences, mut index) = (Vec::new(), 0);
    cases(&guests[1], &images, &recorded, &mut |name, left| {
        if let Some(difference) = difference(message, name, &stock[index], &left) { differences.push(difference); }
        index += 1;
        differences.len() < 20
    })?;
    let seen = guests.each_ref().map(|guest| unsafe { &*guest.context.seen.get() });
    let known = |from: u32, to: u32| from >= STUBS || message.compared.iter().chain(message.unlike).any(|(start, end)| from < *end && to > *start);
    let strays: [Vec<(u32, u32)>; 2] = seen.map(|seen| seen.written.iter().copied().filter(|(from, to)| !known(*from, *to)).collect());
    let code: Vec<(u32, u32)> = unit.sections.iter()
        .flat_map(|(base, bytes)| bytes.chunks_exact(4).enumerate().map(move |(index, word)| (base + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap())))).collect();
    let trials: Vec<_> = code.iter().filter(|(address, _)| seen[1].executed.contains(address))
        .filter_map(|&(address, word)| fault(word).map(|(fault, word)| (fault, Mutation { address, word }))).collect();
    let survives = |mutation| -> Result<bool> {
        let guest = Guest::open(&images, Role::Owned, Some(mutation), false)?;
        let (mut index, mut same) = (0, true);
        cases(&guest, &images, &recorded, &mut |_, left| { same = stock[index] == left; index += 1; same })?;
        Ok(same)
    };
    let trials = if differences.is_empty() { trials } else { Vec::new() };
    let share = trials.len().div_ceil(std::thread::available_parallelism().map_or(1, |count| count.get().min(8))).max(1);
    let missed: Vec<_> = std::thread::scope(|scope| {
        let survives = &survives;
        let threads: Vec<_> = trials.chunks(share).map(|trials| scope.spawn(move || -> Result<Vec<_>> {
            let mut missed = Vec::new();
            for trial in trials { if survives(trial.1)? { missed.push(*trial); } }
            Ok(missed)
        })).collect();
        threads.into_iter().map(|thread| thread.join().unwrap()).collect::<Result<Vec<_>>>()
    })?.concat();
    let unexecuted = code.iter().filter(|(address, word)| !seen[1].executed.contains(address) && fault(*word).is_some()).map(|(address, _)| *address).collect();
    let stock_unexecuted = (from..to).step_by(4).filter(|address| !seen[0].executed.contains(address)).collect();
    let stopped = stock.iter().filter(|left| !left.returned).count();
    let passed = differences.is_empty() && index == stock.len() && strays[0] == strays[1];
    let report = Report { parent: sha256(&parent), configuration: sha256(&configuration), unit: sha256(&unit_bytes), recorded: recorded.len(), calls: index, stopped, stock_stops: seen[0].stops.clone(), differences, strays,
        stack: seen.map(|seen| STACK - seen.lowest), most_instructions: seen.map(|seen| seen.longest), faults: trials.len(), missed, unexecuted, stock_unexecuted, passed };
    write(output, &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(passed)
}
