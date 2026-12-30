//! Compares a still picture's development parameters with stock: from the settings and the shot's facts to the record,
//! from the record to the expanded coefficients, and from the shot to whether its faces are measured. Stock runs from its capture record, with the codes that its own
//! property tables give for the menu's values.
use fujimod_emulator_cpu::{Access, Cpu, Hook, HookRange, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_xm1::bridge::{read, sha256, write};
use linked_unit::{fault, Elf, Fault};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::BTreeSet, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull, sync::atomic::{AtomicU64, Ordering}};

#[path = "linked_unit.rs"]
mod linked_unit;

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "develop-settings-oracle KERNEL0 IMAGE4 IMAGE5 PLAIN PAYLOAD DEVELOP_ELF COMPARE_ELF TABLES OUTPUT_JSON [NATIVE_RUN LABEL]...";

struct Pinned { base: u32, digest: &'static str }
const KERNEL0: Pinned = Pinned { base: 0x40000, digest: "21366ffff7cebc6176b8a8125bf3a9974835a51070a58ea325f7eed8aabd8882" };
const IMAGE4: Pinned = Pinned { base: 0x61c400, digest: "f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16" };
const IMAGE5: Pinned = Pinned { base: 0xbf1a00, digest: "3cd501c07533938ae4d9347616986fd1649005a588c36b5abf05e36ef4fd892a" };
const PLAIN: Pinned = Pinned { base: 0x1100000, digest: "ee211bdaad39005b4f72e3443a76ca194905381a967cab787d6a4ef14e2d889d" };
const PAYLOAD_DIGEST: &str = "8c6f806ef4554128e5be887a76e438a91b7d6cb030c940fc1c8fd6d32d5926c0";
/// The adjustment image that the update carries.
const FALLBACK: (usize, usize) = (0xe0048, 0x42000);

const COLLECT: u32 = 0xe55918;
const TEMPLATE: u32 = 0xe543b0;
const CONFIGURE: u32 = 0xd77a48;
const EXPAND: u32 = 0xd5da2c;
const FACES: u32 = 0xd7a9f0;
const RECORD_ENTRY: &str = "xm1_compare_develop_record";
const FACES_ENTRY: &str = "xm1_compare_faces_measured";
const CONFIGURE_ENTRY: &str = "xm1_pipeline_sensor_configure_descriptor";
const EXPAND_ENTRY: &str = "xm1_pipeline_sensor_submit_descriptor";

const RAM_BYTES: usize = 0x2000000;
const ALIAS: u32 = 0x40000000;
const ADJUSTMENT: u32 = 0x1acd800;
const ADJUSTMENT_BYTES: usize = 0x410000;
const ADJUSTMENT_WORD: u32 = 0x96ca50;
/// Adjustment bytes that stock keeps after their first read.
const CACHE: (u32, u32) = (0x95ada0, 0x95ada0 + 41 * 8);
const OWNED: (u32, usize) = (0x0700_0000, 0x40_0000);

const SCRATCH: u32 = 0x6000_0000;
const CAPTURE: u32 = SCRATCH;
const CAPTURE_BYTES: u32 = 0x326c;
const PACKET: u32 = SCRATCH + 0x4000;
const RECORD: u32 = SCRATCH + 0x5000;
const RECORD_BYTES: u32 = 0x244;
const BLOCK: u32 = SCRATCH + 0x6000;
const BLOCK_BYTES: u32 = 0x1400;
const WORDS: u32 = SCRATCH + 0x8000;
const END: u32 = SCRATCH + 0x9000;
const STACK: u32 = SCRATCH + 0xf000;

struct Dice(u64);
impl Dice {
    fn new(seed: u64) -> Self { Self(0x9e37_79b9_7f4a_7c15 ^ (seed + 1).wrapping_mul(0x2545_f491_4f6c_dd1d)) }
    fn word(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }
    fn below(&mut self, end: u32) -> u32 { self.word() % end }
    fn bytes(&mut self, count: usize) -> Vec<u8> { (0..count.div_ceil(4)).flat_map(|_| self.word().to_le_bytes()).take(count).collect() }
}

/// The request in the word order of the owned comparison entry.
#[derive(Clone, Copy, Debug, Serialize)]
#[repr(C)]
struct Case {
    film: u32, range: u32, highlight: u32, shadow: u32, color: u32, sharpness: u32, noise_reduction: u32,
    sensitivity: u32, sensor_sensitivity: u32, exposure_values: [i32; 2], focal_length: u32, aperture: u32, apertures: [i32; 2], distance: u32, corrected: u32,
    light: u32, lift: u32, gain_blend: u32, threshold: i32, sensor_level: u32, noise_gain: u32, noise_tag: u32, noise_scale: u32, second_preset: u32,
    second_capture: u32, flash: u32, largest_face: u32, grid: [u32; 2], reduction_percent: u32, filtered: u32, reduction: u32, iso: u32,
}
const CASE_WORDS: usize = size_of::<Case>() / 4;
impl Case {
    /// PROVIA with every setting at its middle, ISO 200, 28 mm, F5.6, a full-size picture.
    const PLAIN: Self = Self {
        film: 0, range: 0, highlight: 2, shadow: 2, color: 2, sharpness: 2, noise_reduction: 2,
        sensitivity: 600, sensor_sensitivity: 600, exposure_values: [600, 600], focal_length: 28, aperture: 15, apertures: [434, 497], distance: 0x500, corrected: 1,
        light: 0, lift: 0, gain_blend: 0, threshold: 0, sensor_level: 0x100, noise_gain: 0x2ba, noise_tag: 0, noise_scale: 0x7e, second_preset: 0,
        second_capture: 0, flash: 0, largest_face: 0, grid: [4896, 3264], reduction_percent: 100, filtered: 1, reduction: 4096, iso: 2,
    };
    fn words(&self) -> [u32; CASE_WORDS] { unsafe { std::mem::transmute(*self) } }
    fn random(dice: &mut Dice) -> Self {
        Self {
            film: dice.below(7), range: dice.below(3), highlight: dice.below(5), shadow: dice.below(5), color: dice.below(5), sharpness: dice.below(5), noise_reduction: dice.below(5),
            sensitivity: 400 + dice.below(1100), sensor_sensitivity: 400 + dice.below(1100), exposure_values: [dice.below(1600) as i32, dice.below(1600) as i32],
            focal_length: dice.below(256), aperture: dice.below(256), apertures: [dice.below(1200) as i32 - 100, dice.below(1200) as i32 - 100], distance: dice.word() >> dice.below(32), corrected: dice.below(2),
            light: dice.below(70), lift: dice.below(0x4000), gain_blend: dice.below(256), threshold: dice.below(3000) as i32 - 1500, sensor_level: dice.below(0x1000),
            noise_gain: dice.below(0x1000), noise_tag: dice.below(8), noise_scale: dice.below(0x400), second_preset: dice.below(2),
            second_capture: dice.below(2), flash: dice.below(2), largest_face: dice.below(3) * dice.below(2000), grid: [dice.below(6000), dice.below(4000)], reduction_percent: dice.below(256),
            filtered: dice.below(2), reduction: dice.below(0xc000), iso: dice.below(20),
        }
    }
}

/// The words of the owned entry for the faces.
#[derive(Clone, Copy, Debug, Serialize)]
#[repr(C)]
struct FaceCase { film: u32, light: u32, flash: u32, window: u32, detection: u32, found: u32, first_exposure: u32, combined_readout: u32 }
impl FaceCase {
    fn words(&self) -> [u32; 8] { unsafe { std::mem::transmute(*self) } }
}

/// Every light, film, flash, sensor window and readout for a shot that may measure faces, then drawn shots.
fn face_cases() -> Vec<FaceCase> {
    let mut cases = Vec::new();
    for light in 0..70 { for film in 0..7 { for flash in 0..5 { for window in 0..3 { for combined_readout in 0..2 {
        cases.push(FaceCase { film, light, flash, window, detection: 1, found: 1, first_exposure: 1, combined_readout });
    } } } } }
    let mut dice = Dice::new(5);
    cases.extend((0..4000).map(|_| FaceCase { film: dice.below(7), light: dice.below(256), flash: dice.below(5), window: dice.below(256), detection: dice.below(2), found: dice.below(3) * 0x7fff, first_exposure: dice.below(2), combined_readout: dice.below(2) }));
    cases
}

/// The adjustment bytes that permit measuring.
const PERMISSIONS: [usize; 7] = [0x8300, 0x871f, 0xa63e, 0xa63f, 0xa640, 0xa641, 0xa642];
/// The update's adjustment image, then the same with other permissions.
fn face_adjustments(payload: &[u8]) -> Vec<Vec<u8>> {
    let mut dice = Dice::new(6);
    (0..9).map(|draw| { let mut bytes = adjustment(payload, 0); if draw != 0 { for key in PERMISSIONS { bytes[key] = dice.below(3) as u8; } } bytes }).collect()
}

/// Stock's tables of a property's rows: code, a filler, and the value given on.
#[derive(Clone, Copy)]
enum Property { Film = 0x77ac30, Color = 0x77a810, Sharpness = 0x778620, Highlight = 0x775e24, Shadow = 0x77643c, NoiseReduction = 0x779f10, Iso = 0x77af48 }

struct Seen { executed: BTreeSet<u32>, written: BTreeSet<(u32, u32)>, read: BTreeSet<u32>, settings: BTreeSet<u32> }
struct Context { seen: UnsafeCell<Seen> }
struct Guest { cpu: Box<dyn Cpu>, context: Box<Context>, role: Role, watchdog: u64, _ram: Backing }

fn seen<'a>(data: *mut c_void) -> &'a mut Seen { unsafe { &mut *(*data.cast::<Context>()).seen.get() } }
unsafe fn instruction(address: u64, _: u32, data: *mut c_void) { seen(data).executed.insert(address as u32); }
unsafe fn load(_: Access, address: u64, bytes: i32, _: i64, data: *mut c_void) {
    let address = address as u32 & !ALIAS;
    let set = match address {
        ADJUSTMENT..0x1edd800 => &mut seen(data).settings,
        0x61c400..0x89ec00 | 0xbf1a00..0x10e3860 => &mut seen(data).read,
        _ => return,
    };
    set.extend(address..address + bytes as u32);
}
unsafe fn store(_: Access, address: u64, bytes: i32, _: i64, data: *mut c_void) {
    let address = address as u32 & !ALIAS;
    if !(PACKET & !ALIAS..STACK & !ALIAS).contains(&address) { seen(data).written.insert((address, address + bytes as u32)); }
}

struct Images { stock: Vec<(u32, Vec<u8>)>, owned: [Elf; 2] }
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role { Stock, Owned }
#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }

#[derive(Clone, PartialEq, Eq)]
struct Left { record: Vec<u8>, expanded_record: Vec<u8>, block: Vec<u8>, cache: Vec<u8> }

struct Entries { record: u32, faces: u32, configure: u32, expand: u32 }
impl Images {
    fn entries(&self) -> Result<Entries> {
        let find = |name: &str| self.owned.iter().find_map(|unit| unit.symbols.get(name)).copied().ok_or_else(|| format!("no {name}"));
        Ok(Entries { record: find(RECORD_ENTRY)?, faces: find(FACES_ENTRY)?, configure: find(CONFIGURE_ENTRY)?, expand: find(EXPAND_ENTRY)? })
    }
}

impl Guest {
    fn open(images: &Images, role: Role, mutation: Option<Mutation>, observed: bool) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, u64::from(ALIAS)] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(SCRATCH), 0x10000, 7)?;
        cpu.map_zeroed(u64::from(OWNED.0), OWNED.1, 7)?;
        let context = Box::new(Context { seen: UnsafeCell::new(Seen { executed: BTreeSet::new(), written: BTreeSet::new(), read: BTreeSet::new(), settings: BTreeSet::new() }) });
        let guest = Self { cpu, context, role, watchdog: if mutation.is_some() { 200_000 } else { 0 }, _ram: ram };
        for (base, bytes) in &images.stock { guest.bytes(*base, bytes)?; }
        if role == Role::Owned { for (address, bytes) in images.owned.iter().flat_map(|unit| &unit.sections) { guest.bytes(*address, bytes)?; } }
        if let Some(mutation) = mutation { guest.put(mutation.address, &[mutation.word])?; }
        guest.put(ADJUSTMENT_WORD, &[ADJUSTMENT | ALIAS])?;
        guest.put(END, &[0xeafffffe])?;
        if observed {
            let data: *mut c_void = (&raw const *guest.context).cast_mut().cast();
            unsafe { guest.cpu.install_hooks(&[Hook::Instruction { callback: instruction, data, range: HookRange::All },
                Hook::Memory { callback: load, data, read: true, write: false, range: HookRange::All }, Hook::Memory { callback: store, data, read: false, write: true, range: HookRange::All }])? };
        }
        Ok(guest)
    }
    fn bytes(&self, address: u32, bytes: &[u8]) -> Result<()> { Ok(self.cpu.write_memory(u64::from(address), bytes)?) }
    fn put(&self, address: u32, words: &[u32]) -> Result<()> { self.bytes(address, &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>()) }
    fn take(&self, address: u32, bytes: u32) -> Result<Vec<u8>> { let mut taken = vec![0; bytes as usize]; self.cpu.read_memory(u64::from(address), &mut taken)?; Ok(taken) }
    fn word(&self, address: u32) -> Result<u32> { Ok(u32::from_le_bytes(self.take(address, 4)?.try_into().unwrap())) }
    fn adjust(&self, bytes: &[u8]) -> Result<()> { self.bytes(ADJUSTMENT, bytes)?; self.bytes(CACHE.0, &vec![0; (CACHE.1 - CACHE.0) as usize]) }

    fn call(&self, entry: u32, arguments: &[u32]) -> Result<u32> {
        self.cpu.write_register(arm::CPSR, &0x13u32.to_le_bytes())?;
        for (register, value) in arguments.iter().take(4).enumerate() { self.cpu.write_register(arm::CORE[register], &value.to_le_bytes())?; }
        if arguments.len() > 4 { self.put(STACK, &arguments[4..])?; }
        for (register, value) in [(13, STACK), (14, END)] { self.cpu.write_register(arm::CORE[register], &value.to_le_bytes())?; }
        self.cpu.run(Run { begin: u64::from(entry), until: Some(u64::from(END)), watchdog_us: self.watchdog, instructions: None }).map_err(|error| format!("{entry:#x}: {error:?}"))?;
        let register = |index| -> Result<u32> { let mut bytes = [0; 4]; self.cpu.read_register(index, &mut bytes)?; Ok(u32::from_le_bytes(bytes)) };
        if register(arm::PC)? != END { return Err(format!("{entry:#x} did not return")); }
        register(arm::CORE[0])
    }

    /// The value that the menu's `choice` gives on, by the property's own table.
    fn given(&self, property: Property, choice: u32) -> Result<u32> {
        let row = match property {
            Property::Film => [0, 3, 1, 5, 6, 7, 12][choice as usize],
            Property::Iso => match choice { 0 => 0, 1 => 7, fixed @ 2..18 => fixed + 6, high => high + 7 },
            Property::NoiseReduction => choice,
            _ => 4 - choice,
        };
        self.word(property as u32 + 12 * row + 8)
    }

    /// What a recorded capture record says, in the menu's choices.
    fn facts(&self, capture: &[u8], quarters: u32) -> Result<Case> {
        let word = |offset: usize| u32::from_le_bytes(capture[offset..offset + 4].try_into().unwrap());
        let half = |offset: usize| u32::from(u16::from_le_bytes(capture[offset..offset + 2].try_into().unwrap()));
        let byte = |offset: usize| u32::from(capture[offset]);
        let chosen = |property: Property, offset: usize, choices: u32| {
            (0..choices).find(|choice| self.given(property, *choice) == Ok(word(offset))).ok_or_else(|| format!("no menu value gives {:#x} at {offset:#x}", word(offset)))
        };
        let faces = byte(0x1b74) as usize;
        Ok(Case {
            film: chosen(Property::Film, 0x508, 7)?, range: word(0x2254).wrapping_sub(1), highlight: chosen(Property::Highlight, 0x5f4, 5)?, shadow: chosen(Property::Shadow, 0x5f8, 5)?,
            color: chosen(Property::Color, 0x504, 5)?, sharpness: chosen(Property::Sharpness, 0x500, 5)?, noise_reduction: chosen(Property::NoiseReduction, 0x524, 5)?,
            sensitivity: half(0x2244), sensor_sensitivity: half(0x224c), exposure_values: [word(0x223c) as i32, word(0x2240) as i32], focal_length: byte(0x2220), aperture: byte(0x2258),
            apertures: [word(0x668) as i32, word(0x664) as i32], distance: word(0x2710), corrected: u32::from(word(0x62c) == 0), light: word(0x2250), lift: half(0x2246), gain_blend: byte(0x2248),
            threshold: i32::from(half(0x2264) as i16), sensor_level: half(0x2290), noise_gain: half(0x2700), noise_tag: byte(0x2702), noise_scale: half(0x2704), second_preset: u32::from(word(0x2708) != 0),
            second_capture: u32::from(word(0x548) == 1), flash: u32::from(half(0x6c2) != 0), largest_face: (0..faces).map(|face| half(0x1b74 + 44 * face + 30)).max().unwrap_or(0),
            grid: [word(0x448), word(0x44c)], reduction_percent: byte(0x270e), filtered: 1, reduction: quarters << 10, iso: chosen(Property::Iso, 0x4bc, 20)?,
        })
    }

    fn capture(&self, case: &Case, noise: &mut Dice) -> Result<u32> {
        let given = |property: Property, choice: u32| self.given(property, choice);
        let mut capture = noise.bytes(CAPTURE_BYTES as usize);
        let mut word = |offset: usize, value: u32| capture[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        word(0x78, 0);
        word(0x4a8, 0);
        word(0x4b4, 0x21 + noise.below(4));
        // Codes 1 to 4 are AUTO as well.
        let limit = if case.iso == 0 { noise.below(5) } else { 0 };
        word(0x4bc, given(Property::Iso, case.iso)? + limit);
        word(0x504, given(Property::Color, case.color)?);
        word(0x500, given(Property::Sharpness, case.sharpness)?);
        word(0x508, given(Property::Film, case.film)?);
        word(0x524, given(Property::NoiseReduction, case.noise_reduction)?);
        word(0x5f4, given(Property::Highlight, case.highlight)?);
        word(0x5f8, given(Property::Shadow, case.shadow)?);
        word(0x530, 0);
        word(0x548, case.second_capture);
        word(0x62c, 1 - case.corrected);
        word(0x668, case.apertures[0] as u32);
        word(0x664, case.apertures[1] as u32);
        word(0x448, case.grid[0]);
        word(0x44c, case.grid[1]);
        word(0x6c0, case.flash << 16);
        word(0x223c, case.exposure_values[0] as u32);
        word(0x2240, case.exposure_values[1] as u32);
        word(0x2244, case.sensitivity | case.lift << 16);
        word(0x2248, case.gain_blend);
        word(0x224c, case.sensor_sensitivity);
        word(0x2250, case.light);
        word(0x2254, case.range + 1);
        word(0x2258, case.aperture);
        word(0x2264, case.threshold as u32);
        word(0x2290, case.sensor_level);
        word(0x2710, case.distance);
        word(0x2700, case.noise_gain | case.noise_tag << 16);
        word(0x2704, case.noise_scale);
        word(0x2708, case.second_preset);
        word(0x270c, case.reduction_percent << 16);
        word(0x2220, case.focal_length);
        word(0x1b74, 2 * u32::from(case.largest_face != 0));
        word(0x1b74 + 0x1c, case.largest_face / 2 << 16);
        word(0x1b74 + 0x1c + 0x2c, case.largest_face << 16);
        self.bytes(CAPTURE, &capture)?;
        Ok(if case.filtered == 1 { 14 } else { 8 })
    }

    /// Bit 0 for the picture, bit 1 for the RAW file's.
    fn faces(&self, entries: &Entries, case: &FaceCase, noise: &mut Dice) -> Result<u32> {
        if self.role == Role::Owned { self.put(WORDS, &case.words())?; return self.call(entries.faces, &[WORDS]); }
        let film = self.given(Property::Film, case.film)?;
        let readout = noise.word() & !0x3000 | if case.combined_readout == 1 { 0x3000 } else { noise.below(3) << 12 };
        let mode = 0x21 + noise.below(4);
        let mut measured = 0;
        for (bit, light) in [case.light, 0].into_iter().enumerate() {
            self.put(PACKET, &[2 - case.first_exposure | case.found << 16, noise.word(), mode, 0, noise.word(), light, case.flash, film, noise.word(), readout, case.detection, [1, 2, 0][case.window.min(2) as usize]])?;
            self.call(FACES, &[PACKET, RECORD])?;
            let answer = self.take(RECORD, 12)?;
            let answer: Vec<u32> = answer.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect();
            if answer[0] != answer[2] || answer[1] != 0 { return Err(format!("{FACES:#x} answers {answer:?}")); }
            measured |= answer[0] << bit;
        }
        Ok(measured)
    }

    fn develop(&self, entries: &Entries, case: &Case, noise: &mut Dice) -> Result<Left> { self.develop_from(entries, case, noise, None) }
    fn develop_from(&self, entries: &Entries, case: &Case, noise: &mut Dice, capture: Option<&[u8]>) -> Result<Left> {
        self.put(RECORD, &[0; RECORD_BYTES as usize / 4])?;
        let (template, record, configure, expand) = if self.role == Role::Stock {
            self.put(PACKET, &[0; 0x184])?;
            let operation = match capture { Some(capture) => { self.bytes(CAPTURE, capture)?; 14 } None => self.capture(case, noise)? };
            self.call(COLLECT, &[CAPTURE, RECORD, PACKET, operation, 0])?;
            let (mut quarters, mut end) = (0, 0x800);
            if case.reduction >= 0x400 { quarters = 1; while case.reduction >= end { quarters += 1; end += 0x400; if end == 0xa400 { break; } } }
            self.put(RECORD + 0xf0, &[quarters])?;
            self.put(RECORD + 0x140, &[0])?;
            (self.call(TEMPLATE, &[CAPTURE, operation])?, self.take(RECORD, RECORD_BYTES)?, CONFIGURE, EXPAND)
        } else {
            self.put(WORDS, &case.words())?;
            if self.call(entries.record, &[WORDS, RECORD])? != 1 { return Err("the owned entry refused the case".into()); }
            (2, self.take(RECORD, RECORD_BYTES)?, entries.configure, entries.expand)
        };
        self.call(configure, &[RECORD, template, 0])?;
        self.call(expand, &[BLOCK, RECORD])?;
        Ok(Left { record, expanded_record: self.take(RECORD, RECORD_BYTES)?, block: self.take(BLOCK, BLOCK_BYTES)?, cache: self.take(CACHE.0, CACHE.1 - CACHE.0)? })
    }
}

/// The still picture's record and block as a stock run left them, with the capture record they came from.
struct Recording { run: String, label: String, capture: Vec<u8>, record: Vec<u8>, block: Vec<u8>, adjustment: Vec<u8> }
const RECORDED_CAPTURE: u32 = 0x1f9d_bb60;
const RECORDED_BLOCK: u32 = 0x157_a760;
const RECORDED_RECORD: u32 = 0x157_ba9c;
const RECORDED_ADJUSTMENT: (u32, u32) = (0xa000, 0xce00);
/// The part of the block that stock clears and fills.
const FILLED: usize = 0x1260;
/// Filled when the block goes to the registers (`0xd5da58`), from the grid that the word behind it names.
const GRID: std::ops::Range<usize> = 0x24e..0xf1e;

fn recording(path: &PathBuf, label: &str) -> Result<Recording> {
    let bytes = read(path)?;
    let document: serde_json::Value = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    let samples = document["samples"].as_array().ok_or("no samples")?;
    let taken = |label: Option<&str>, address: u32, count: usize| -> Result<Vec<u8>> {
        samples.iter().filter(|sample| label.is_none_or(|label| sample["label"] == label)).flat_map(|sample| sample["reads"].as_array().into_iter().flatten()).find_map(|read| {
            let start = read["address"].as_u64().or_else(|| u64::from_str_radix(read["address"].as_str()?.trim_start_matches("0x"), 16).ok())? as u32 & !ALIAS;
            let text = read["bytes"].as_str()?;
            let from = 2 * address.checked_sub(start)? as usize;
            (0..count).map(|index| u8::from_str_radix(text.get(from + 2 * index..from + 2 * index + 2)?, 16).ok()).collect()
        }).ok_or_else(|| format!("{} has no {address:#x} at {label:?}", path.display()))
    };
    Ok(Recording {
        run: sha256(&bytes), label: label.into(), capture: taken(Some(label), RECORDED_CAPTURE, CAPTURE_BYTES as usize)?, record: taken(Some(label), RECORDED_RECORD, RECORD_BYTES as usize)?,
        block: taken(Some(label), RECORDED_BLOCK, FILLED)?, adjustment: taken(None, ADJUSTMENT + RECORDED_ADJUSTMENT.0, (RECORDED_ADJUSTMENT.1 - RECORDED_ADJUSTMENT.0) as usize)?,
    })
}

/// `stock` compares stock's functions here with the recorded bytes, `owned` ours with them.
#[derive(Serialize)]
struct Recorded { run: String, label: String, case: Case, adjustment_is_the_updates: bool, stock: Vec<(&'static str, u32)>, owned: Vec<(&'static str, u32)> }

fn compare_recording(images: &Images, entries: &Entries, payload: &[u8], recording: Recording) -> Result<Recorded> {
    let (from, to) = (RECORDED_ADJUSTMENT.0 as usize, RECORDED_ADJUSTMENT.1 as usize);
    let mut bytes = adjustment(payload, 0);
    let adjustment_is_the_updates = bytes[from..to] == recording.adjustment;
    bytes[from..to].copy_from_slice(&recording.adjustment);
    // No run has read these. They decide the threshold stage, which is off in the recordings.
    bytes[FALLBACK.1..].fill(0);
    let guests = [Guest::open(images, Role::Stock, None, false)?, Guest::open(images, Role::Owned, None, false)?];
    let quarters = u32::from_le_bytes(recording.record[0xf0..0xf4].try_into().unwrap());
    let case = guests[0].facts(&recording.capture, quarters)?;
    let [stock, owned] = [0, 1].map(|role: usize| -> Result<_> {
        guests[role].adjust(&bytes)?;
        let left = guests[role].develop_from(entries, &case, &mut Dice::new(0), Some(&recording.capture))?;
        let unequal = |name, recorded: &[u8], left: &[u8]| recorded.iter().zip(left).enumerate().filter(|(at, (recorded, left))| recorded != left && !(name == "block" && GRID.contains(at))).map(|(at, _)| (name, at as u32)).take(12).collect::<Vec<_>>();
        Ok([unequal("record", &recording.record, &left.expanded_record), unequal("block", &recording.block, &left.block)].concat())
    });
    Ok(Recorded { run: recording.run, label: recording.label, case, adjustment_is_the_updates, stock: stock?, owned: owned? })
}

#[derive(Serialize)]
struct Difference { case: Case, field: &'static str, first: u32, stock: u8, owned: u8 }
fn difference(case: &Case, stock: &Left, owned: &Left) -> Option<Difference> {
    [("record", &stock.record, &owned.record), ("expanded record", &stock.expanded_record, &owned.expanded_record), ("block", &stock.block, &owned.block), ("cache", &stock.cache, &owned.cache)]
        .into_iter().find_map(|(field, stock, owned)| stock.iter().zip(owned).position(|(stock, owned)| stock != owned)
            .map(|at| Difference { case: *case, field, first: at as u32, stock: stock[at], owned: owned[at] }))
}

/// One value of one field at a time, through its whole range where that is small.
fn singles() -> Vec<Case> {
    let mut cases = Vec::new();
    for film in 0..7 {
        let plain = Case { film, ..Case::PLAIN };
        let mut sweep = |values: std::ops::Range<u32>, set: &dyn Fn(&mut Case, u32)| cases.extend(values.map(|value| { let mut case = plain; set(&mut case, value); case }));
        sweep(0..3, &|case, value| case.range = value);
        sweep(0..5, &|case, value| case.highlight = value);
        sweep(0..5, &|case, value| case.shadow = value);
        sweep(0..5, &|case, value| case.color = value);
        sweep(0..5, &|case, value| case.sharpness = value);
        sweep(0..5, &|case, value| case.noise_reduction = value);
        sweep(0..20, &|case, value| case.iso = value);
        sweep(300..1500, &|case, value| { case.sensitivity = value; case.sensor_sensitivity = value; });
        sweep(300..1500, &|case, value| case.sensor_sensitivity = value);
        sweep(0..256, &|case, value| case.focal_length = value);
        sweep(0..256, &|case, value| case.aperture = value);
        sweep(0..1200, &|case, value| case.apertures[1] = value as i32 - 100);
        sweep(0..256, &|case, value| case.light = value);
        sweep(0..256, &|case, value| case.gain_blend = value);
        sweep(0..256, &|case, value| case.lift = value * 64);
        sweep(0..300, &|case, value| case.threshold = 10 * value as i32 - 1500);
        sweep(0..256, &|case, value| case.noise_gain = value * 16);
        sweep(0..256, &|case, value| case.noise_scale = value * 4);
        sweep(0..256, &|case, value| case.reduction = value * 0xc0);
        sweep(0..256, &|case, value| case.distance = value * 0x40);
        for flag in [|case: &mut Case| case.corrected ^= 1, |case: &mut Case| case.flash ^= 1, |case: &mut Case| case.second_capture ^= 1, |case: &mut Case| case.second_preset ^= 1, |case: &mut Case| case.filtered ^= 1] {
            let mut case = plain;
            flag(&mut case);
            cases.push(case);
        }
    }
    cases
}

/// One sensitivity in each band.
const SENSITIVITIES: [u32; 10] = [400, 500, 600, 700, 800, 900, 1000, 1100, 1200, 1300];
/// L, M and S.
const REDUCTIONS: [u32; 3] = [4096, 5803, 8035];
const PRODUCT: u64 = 7 * 3 * 5 * 5 * 5 * 5 * 5 * 10;
fn combination(mut index: u64) -> Case {
    let drawn = Dice::new(index).below(9);
    let mut digit = |base: u64| { let digit = index % base; index /= base; digit as u32 };
    let mut case = Case { film: digit(7), range: digit(3), highlight: digit(5), shadow: digit(5), color: digit(5), sharpness: digit(5), noise_reduction: digit(5), ..Case::PLAIN };
    case.sensitivity = SENSITIVITIES[digit(10) as usize];
    case.sensor_sensitivity = case.sensitivity;
    case.reduction = REDUCTIONS[(drawn / 3) as usize];
    case.iso = drawn % 3;
    case
}

/// The groups that use the update's adjustment image come first.
const REAL_GROUPS: usize = 2;
/// A fault meets every such case. The number shares no factor with a sweep's length.
const FAULT_STRIDE: usize = 17;

struct Group { name: &'static str, adjustment: Vec<u8>, cases: Vec<Case> }

/// The bytes past the update's adjustment image are drawn: what a camera keeps there is its own.
fn adjustment(payload: &[u8], seed: u64) -> Vec<u8> {
    let mut bytes = Dice::new(1000 + seed).bytes(ADJUSTMENT_BYTES);
    bytes[..FALLBACK.1].copy_from_slice(&payload[FALLBACK.0..FALLBACK.0 + FALLBACK.1]);
    bytes
}

fn groups(payload: &[u8], drawn: usize) -> Vec<Group> {
    let random = |seed: u64, count: usize| { let mut dice = Dice::new(seed); (0..count).map(|_| Case::random(&mut dice)).collect::<Vec<_>>() };
    let mut groups = vec![
        Group { name: "single values", adjustment: adjustment(payload, 0), cases: singles() },
        Group { name: "random values", adjustment: adjustment(payload, 1), cases: random(1, drawn) },
    ];
    for seed in 0..12 {
        // Selections are small numbers, coefficients any byte.
        let mut dice = Dice::new(2000 + seed);
        let limit = [256, 24, 8, 4][seed as usize % 4];
        let mut bytes: Vec<u8> = (0..ADJUSTMENT_BYTES).map(|_| dice.below(limit) as u8).collect();
        if seed % 3 != 0 { bytes[0xb5] = 0; bytes[0xcb74] = 0; }
        groups.push(Group { name: "random values, a drawn adjustment", adjustment: bytes, cases: random(10 + seed, drawn / 4) });
    }
    groups
}

/// Hands every `stride`th case and its place to `take`, which ends the run by answering false.
fn each_group(guest: &Guest, entries: &Entries, groups: &[Group], stride: usize, take: &mut dyn FnMut(usize, &Case, Result<Left>) -> bool) -> Result<()> {
    let mut place = 0;
    for (seed, group) in groups.iter().enumerate() {
        guest.adjust(&group.adjustment)?;
        let mut noise = Dice::new(seed as u64);
        for case in &group.cases {
            if place % stride == 0 && !take(place, case, guest.develop(entries, case, &mut noise)) { return Ok(()); }
            place += 1;
        }
    }
    Ok(())
}

fn ranges(addresses: &BTreeSet<u32>) -> Vec<(u32, u32)> {
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for &address in addresses { match ranges.last_mut() { Some(last) if last.1 == address => last.1 += 1, _ => ranges.push((address, address + 1)) } }
    ranges
}

fn threads() -> usize { std::thread::available_parallelism().map_or(1, |count| count.get().min(8)) }

/// The first two columns of the table list: start and end.
fn listed(bytes: &[u8]) -> Result<Vec<(u32, u32)>> {
    let text = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
    let address = |text: Option<&str>| text.and_then(|text| u32::from_str_radix(text.strip_prefix("0x")?, 16).ok()).ok_or("a table row without two addresses");
    text.lines().filter(|line| line.starts_with("0x")).map(|line| { let mut columns = line.split('\t'); Ok((address(columns.next())?, address(columns.next())?)) }).collect()
}

/// Every combination of the picture settings in each sensitivity band, with a drawn picture size and AUTO, L or a fixed ISO.
fn product(images: &Images, entries: &Entries, adjustment: &[u8]) -> Result<(u64, Vec<Difference>)> {
    let next = AtomicU64::new(0);
    let run = || -> Result<(u64, Vec<Difference>)> {
        let guests = [Guest::open(images, Role::Stock, None, false)?, Guest::open(images, Role::Owned, None, false)?];
        for guest in &guests { guest.adjust(adjustment)?; }
        let (mut noise, mut done, mut differences) = (Dice::new(77), 0, Vec::new());
        loop {
            let from = next.fetch_add(512, Ordering::Relaxed);
            if from >= PRODUCT || differences.len() >= 20 { return Ok((done, differences)); }
            for index in from..(from + 512).min(PRODUCT) {
                let case = combination(index);
                differences.extend(difference(&case, &guests[0].develop(entries, &case, &mut noise)?, &guests[1].develop(entries, &case, &mut noise)?));
                done += 1;
            }
        }
    };
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads()).map(|_| scope.spawn(run)).collect();
        let mut total = (0, Vec::new());
        for handle in handles { let (done, differences) = handle.join().unwrap()?; total.0 += done; total.1.extend(differences); }
        Ok(total)
    })
}

#[derive(Serialize)]
struct Report {
    develop: String, compare: String, recordings: Vec<Recorded>,
    groups: Vec<(&'static str, usize)>, combinations: u64, differences: Vec<Difference>,
    /// How often stock answered none, the picture alone, the RAW file alone and both.
    face_answers: [usize; 4], face_differences: Vec<(FaceCase, u32, u32)>,
    distinct_records: usize, distinct_blocks: usize,
    faults: usize, missed: Vec<(Fault, Mutation)>, unexecuted: Vec<u32>,
    stores: [Vec<(u32, u32)>; 2], tables: [Vec<(u32, u32)>; 2], unlisted: Vec<(u32, u32)>, adjustment_read: [Vec<(u32, u32)>; 2], passed: bool,
}

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("develop-settings-oracle: {error}"); ExitCode::from(2) }
    }
}

fn pinned(path: &PathBuf, digest: &str) -> Result<Vec<u8>> {
    let bytes = read(path)?;
    if sha256(&bytes) != digest { return Err(format!("{} is not stock 1.50", path.display())); }
    Ok(bytes)
}

fn report() -> Result<bool> {
    let arguments: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [kernel0, image4, image5, plain, payload, develop, compare, tables, output, recordings @ ..] = arguments.as_slice() else { return Err(USAGE.into()) };
    let stock = [(kernel0, KERNEL0), (image4, IMAGE4), (image5, IMAGE5), (plain, PLAIN)].into_iter().map(|(path, image)| Ok((image.base, pinned(path, image.digest)?))).collect::<Result<Vec<_>>>()?;
    let payload = pinned(payload, PAYLOAD_DIGEST)?;
    if recordings.len() % 2 != 0 { return Err(USAGE.into()); }
    let recordings = recordings.chunks(2).map(|pair| recording(&pair[0], pair[1].to_str().ok_or("a label")?)).collect::<Result<Vec<_>>>()?;
    let (develop, compare) = (read(develop)?, read(compare)?);
    let images = Images { stock, owned: [Elf::parse(&develop)?, Elf::parse(&compare)?] };
    let entries = images.entries()?;
    let listed = listed(&read(tables)?)?;
    let recordings = recordings.into_iter().map(|recording| compare_recording(&images, &entries, &payload, recording)).collect::<Result<Vec<_>>>()?;

    let shown = groups(&payload, 4000);
    let mut expected = Vec::new();
    let observed = [Guest::open(&images, Role::Stock, None, true)?, Guest::open(&images, Role::Owned, None, true)?];
    let owned_reads = || &unsafe { &*observed[1].context.seen.get() }.read;
    // With drawn selections both sides read past a table's end.
    let real_cases: usize = shown[..REAL_GROUPS].iter().map(|group| group.cases.len()).sum();
    let mut unlisted = Vec::new();
    let mut problem = None;
    each_group(&observed[0], &entries, &shown, 1, &mut |_, _, left| { match left { Ok(left) => expected.push(left), Err(error) => problem = Some(error) } problem.is_none() })?;
    if let Some(error) = problem { return Err(format!("stock: {error}")); }
    let mut differences = Vec::new();
    each_group(&observed[1], &entries, &shown, 1, &mut |index, case, left| {
        if index + 1 == real_cases { unlisted = ranges(&owned_reads().iter().copied().filter(|address| !listed.iter().any(|(from, to)| (*from..*to).contains(address))).collect()); }
        match left { Ok(left) => differences.extend(difference(case, &expected[index], &left)), Err(error) => problem = Some(error) }
        problem.is_none() && differences.len() < 20
    })?;
    if let Some(error) = problem { return Err(format!("owned: {error}")); }
    let distinct = |part: fn(&Left) -> &Vec<u8>| expected.iter().map(part).collect::<BTreeSet<_>>().len();
    let (distinct_records, distinct_blocks) = (distinct(|left| &left.record), distinct(|left| &left.block));

    let combinations = if differences.is_empty() { let (done, found) = product(&images, &entries, &shown[0].adjustment)?; differences.extend(found); done } else { 0 };

    let (cases, adjustments) = (face_cases(), face_adjustments(&payload));
    let mut noise = Dice::new(78);
    let mut measured = [Vec::new(), Vec::new()];
    for (guest, answers) in observed.iter().zip(&mut measured) {
        for adjustment in &adjustments { guest.adjust(adjustment)?; for case in &cases { answers.push(guest.faces(&entries, case, &mut noise)?); } }
    }
    let [measured, owned] = measured;
    let face_differences: Vec<_> = (0..measured.len()).filter(|&at| measured[at] != owned[at]).take(20).map(|at| (cases[at % cases.len()], measured[at], owned[at])).collect();
    let face_answers = [0, 1, 2, 3].map(|answer| measured.iter().filter(|given| **given == answer).count());

    let executed = &unsafe { &*observed[1].context.seen.get() }.executed;
    let code: Vec<(u32, u32)> = images.owned.iter().flat_map(|unit| &unit.sections)
        .flat_map(|(base, bytes)| bytes.chunks_exact(4).enumerate().map(move |(index, word)| (base + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap())))).collect();
    let compared = &images.owned[1].sections;
    let unexecuted = code.iter().filter(|(address, word)| compared.iter().any(|(base, bytes)| (*base..base + bytes.len() as u32).contains(address)) && !executed.contains(address) && fault(*word).is_some()).map(|(address, _)| *address).collect();
    let each = |part: &dyn Fn(&Seen) -> Vec<(u32, u32)>| [0, 1].map(|index: usize| part(unsafe { &*observed[index].context.seen.get() }));
    let bytes = |stores: &BTreeSet<(u32, u32)>| stores.iter().flat_map(|(from, to)| *from..*to).collect::<BTreeSet<_>>();
    let passed = unlisted.is_empty() && differences.is_empty() && face_differences.is_empty() && recordings.iter().all(|recorded| recorded.stock.is_empty() && recorded.owned.is_empty());
    let mut report = Report {
        develop: sha256(&develop), compare: sha256(&compare), recordings,
        groups: shown.iter().map(|group| (group.name, group.cases.len())).collect(), combinations, differences, face_answers, face_differences, distinct_records, distinct_blocks,
        faults: 0, missed: Vec::new(), unexecuted, stores: each(&|seen| ranges(&bytes(&seen.written))), tables: each(&|seen| ranges(&seen.read)), unlisted, adjustment_read: each(&|seen| ranges(&seen.settings)), passed,
    };
    let save = |report: &Report| -> Result<()> { write(output, &serde_json::to_vec_pretty(report).map_err(|error| error.to_string())?) };
    save(&report)?;

    let trials: Vec<_> = if passed { code.iter().filter(|(address, _)| executed.contains(address)).filter_map(|&(address, word)| fault(word).map(|(fault, word)| (fault, Mutation { address, word }))).collect() } else { Vec::new() };
    let survives = |mutation| -> bool {
        let Ok(guest) = Guest::open(&images, Role::Owned, Some(mutation), false) else { return false };
        let mut same = true;
        each_group(&guest, &entries, &shown, FAULT_STRIDE, &mut |index, _, left| { same = left.is_ok_and(|left| left == expected[index]); same }).is_ok() && same
            && adjustments.iter().enumerate().all(|(place, adjustment)| guest.adjust(adjustment).is_ok() && cases.iter().enumerate().step_by(FAULT_STRIDE)
                .all(|(at, case)| guest.faces(&entries, case, &mut Dice::new(0)) == Ok(measured[place * cases.len() + at])))
    };
    let next = AtomicU64::new(0);
    report.faults = trials.len();
    report.missed = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads()).map(|_| scope.spawn(|| {
            let mut missed = Vec::new();
            while let Some(trial) = trials.get(next.fetch_add(1, Ordering::Relaxed) as usize) { if survives(trial.1) { missed.push(*trial); } }
            missed
        })).collect();
        handles.into_iter().flat_map(|handle| handle.join().unwrap()).collect()
    });
    save(&report)?;
    Ok(passed)
}
