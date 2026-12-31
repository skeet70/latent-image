//! Compares a still picture's development parameters with stock: from the settings and the shot's facts to the record,
//! from the record to the expanded coefficients, and from the shot to whether its faces are measured. Stock runs from its capture record, with the codes that its own
//! property tables give for the menu's values.
use fujimod_emulator_cpu::{Access, Cpu, Hook, HookRange, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, linked_unit::{fault, Elf, Fault}};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::BTreeSet, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull, sync::atomic::{AtomicU64, Ordering}};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "develop-settings-oracle [conditions] KERNEL0 IMAGE4 IMAGE5 PLAIN PAYLOAD DEVELOP_ELF COMPARE_ELF TABLES OUTPUT_JSON [NATIVE_RUN LABEL]...";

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
const CONDITIONS: u32 = 0xe804c0;
const RECORD_ENTRY: &str = "xm1_compare_develop_record";
const FACES_ENTRY: &str = "xm1_compare_faces_measured";
const READOUT: u32 = 0xe79e64;
const READ: u32 = 0xe7d6f0;
const READOUT_ENTRY: &str = "xm1_compare_readout";
const READ_ENTRY: &str = "xm1_compare_read_picture";
const CONDITIONS_ENTRY: &str = "xm1_compare_conditions";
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

/// SR+, which takes the recognised scene.
const RECOGNISING: u32 = 1;
/// The codes with a kind in stock's switch at `0xd78088`, without the two for several exposures.
const SCENE_CODES: [std::ops::RangeInclusive<u32>; 9] = [0x02..=0x18, 0x1a..=0x1d, 0x1f..=0x1f, 0x21..=0x25, 0x2c..=0x2c, 0x2e..=0x3a, 0x3e..=0x3e, 0x40..=0x49, 0x4c..=0x67];
const SCENES: u32 = 86;
fn listed_scene(index: u32) -> u32 { SCENE_CODES.into_iter().flatten().nth((index % SCENES) as usize).unwrap() }

/// The request in the word order of the owned comparison entry.
#[derive(Clone, Copy, Debug, Serialize)]
#[repr(C)]
struct Case {
    film: u32, range: u32, highlight: u32, shadow: u32, color: u32, sharpness: u32, noise_reduction: u32,
    sensitivity: u32, sensor_sensitivity: u32, exposure_values: [i32; 2], focal_length: u32, aperture: u32, apertures: [i32; 2], distance: u32, corrected: u32,
    light: u32, lift: u32, gain_blend: u32, threshold: i32, sensor_level: u32, noise_gain: u32, noise_tag: u32, noise_scale: u32, second_preset: u32,
    second_capture: u32, flash: u32, largest_face: u32, grid: [u32; 2], reduction_percent: u32, filtered: u32, reduction: u32, iso: u32,
    position: u32, recognised: u32,
}
const CASE_WORDS: usize = size_of::<Case>() / 4;
impl Case {
    /// PROVIA with every setting at its middle, ISO 200, 28 mm, F5.6, a full-size picture.
    const PLAIN: Self = Self {
        film: 0, range: 0, highlight: 2, shadow: 2, color: 2, sharpness: 2, noise_reduction: 2,
        sensitivity: 600, sensor_sensitivity: 600, exposure_values: [600, 600], focal_length: 28, aperture: 15, apertures: [434, 497], distance: 0x500, corrected: 1,
        light: 0, lift: 0, gain_blend: 0, threshold: 0, sensor_level: 0x100, noise_gain: 0x2ba, noise_tag: 0, noise_scale: 0x7e, second_preset: 0,
        second_capture: 0, flash: 0, largest_face: 0, grid: [4896, 3264], reduction_percent: 100, filtered: 1, reduction: 4096, iso: 2,
        position: 0x22, recognised: 0,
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
            position: match dice.below(3) { 0 => RECOGNISING, 1 => 0x21 + dice.below(5), _ => listed_scene(dice.word()) }, recognised: listed_scene(dice.word()),
        }
    }
}

/// The words of the owned entry for the faces.
#[derive(Clone, Copy, Debug, Serialize)]
#[repr(C)]
struct FaceCase { film: u32, light: u32, flash: u32, window: u32, detection: u32, found: u32, first_exposure: u32, combined_readout: u32, position: u32, recognised: u32 }
impl FaceCase {
    fn words(&self) -> [u32; 10] { unsafe { std::mem::transmute(*self) } }
}

/// Every light, film, flash, sensor window and readout for a shot that may measure faces, then drawn shots.
fn face_cases() -> Vec<FaceCase> {
    let mut cases = Vec::new();
    for light in 0..70 { for film in 0..7 { for flash in 0..5 { for window in 0..3 { for combined_readout in 0..2 {
        cases.push(FaceCase { film, light, flash, window, detection: 1, found: 1, first_exposure: 1, combined_readout, position: 0x22, recognised: 0 });
    } } } } }
    for scene in 0..SCENES { for light in [0, 5] { for film in 0..7 { for flash in [1, 3] { for bits in 0..16 {
        let [chosen, detection, first_exposure, combined_readout] = [0, 1, 2, 3].map(|bit| bits >> bit & 1);
        let code = listed_scene(scene);
        let (position, recognised) = if chosen == 1 { (code, 0) } else { (RECOGNISING, code) };
        cases.push(FaceCase { film, light, flash, window: 0, detection, found: 1, first_exposure, combined_readout, position, recognised });
    } } } } }
    let mut dice = Dice::new(5);
    cases.extend((0..4000).map(|_| FaceCase { film: dice.below(7), light: dice.below(256), flash: dice.below(5), window: dice.below(256), detection: dice.below(2), found: dice.below(3) * 0x7fff, first_exposure: dice.below(2), combined_readout: dice.below(2), position: 0x21 + dice.below(5), recognised: 0 }));
    cases
}

/// The adjustment bytes that permit measuring.
const PERMISSIONS: [usize; 13] = [0x794e, 0x7951, 0x7952, 0x7953, 0x7954, 0x7955, 0x8300, 0x871f, 0xa63e, 0xa63f, 0xa640, 0xa641, 0xa642];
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

struct Entries { record: u32, faces: u32, conditions: u32, readout: u32, read: u32, configure: u32, expand: u32 }
impl Images {
    fn entries(&self) -> Result<Entries> {
        let find = |name: &str| self.owned.iter().find_map(|unit| unit.symbols.get(name)).copied().ok_or_else(|| format!("no {name}"));
        Ok(Entries { record: find(RECORD_ENTRY)?, faces: find(FACES_ENTRY)?, conditions: find(CONDITIONS_ENTRY)?, readout: find(READOUT_ENTRY)?, read: find(READ_ENTRY)?, configure: find(CONFIGURE_ENTRY)?, expand: find(EXPAND_ENTRY)? })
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
            position: word(0x4b4), recognised: word(0x638),
        })
    }

    fn capture(&self, case: &Case, noise: &mut Dice) -> Result<u32> {
        let given = |property: Property, choice: u32| self.given(property, choice);
        let mut capture = noise.bytes(CAPTURE_BYTES as usize);
        let mut word = |offset: usize, value: u32| capture[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        word(0x78, 0);
        word(0x4a8, 0);
        word(0x4b4, case.position);
        word(0x638, case.recognised);
        // Bit 10 is for a picture made of several exposures.
        word(0x710, noise.word() & !0x400);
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
        let mode = if case.position == RECOGNISING { case.recognised } else { case.position };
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
struct Recording { run: String, label: String, capture: Vec<u8>, record: Vec<u8>, block: Vec<u8>, adjustment: Vec<u8>, thresholds: Option<Vec<u8>> }
const RECORDED_CAPTURE: u32 = 0x1f9d_bb60;
const RECORDED_BLOCK: u32 = 0x157_a760;
const RECORDED_RECORD: u32 = 0x157_ba9c;
const RECORDED_ADJUSTMENT: (u32, u32) = (0xa000, 0xce00);
/// The bytes behind the update's adjustment image that the coefficients depend on. The threshold stage hangs on them.
const RECORDED_THRESHOLDS: (u32, usize) = (0x3e_3d00, 0x100);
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
        thresholds: taken(None, ADJUSTMENT + RECORDED_THRESHOLDS.0, RECORDED_THRESHOLDS.1).ok(),
    })
}

/// `stock` compares stock's functions here with the recorded bytes, `owned` ours with them.
#[derive(Serialize)]
struct Recorded { run: String, label: String, case: Case, adjustment_is_the_updates: bool, thresholds_recorded: bool, stock: Vec<(&'static str, u32)>, owned: Vec<(&'static str, u32)> }

fn compare_recording(images: &Images, entries: &Entries, payload: &[u8], recording: Recording) -> Result<Recorded> {
    let (from, to) = (RECORDED_ADJUSTMENT.0 as usize, RECORDED_ADJUSTMENT.1 as usize);
    let mut bytes = adjustment(payload, 0);
    let adjustment_is_the_updates = bytes[from..to] == recording.adjustment;
    bytes[from..to].copy_from_slice(&recording.adjustment);
    // Without the recorded bytes the threshold stage is off, as in the recordings that lack them.
    bytes[FALLBACK.1..].fill(0);
    if let Some(thresholds) = &recording.thresholds { bytes[RECORDED_THRESHOLDS.0 as usize..][..RECORDED_THRESHOLDS.1].copy_from_slice(thresholds); }
    let guests = [Guest::open(images, Role::Stock, None, false)?, Guest::open(images, Role::Owned, None, false)?];
    let quarters = u32::from_le_bytes(recording.record[0xf0..0xf4].try_into().unwrap());
    let case = guests[0].facts(&recording.capture, quarters)?;
    let [stock, owned] = [0, 1].map(|role: usize| -> Result<_> {
        guests[role].adjust(&bytes)?;
        let left = guests[role].develop_from(entries, &case, &mut Dice::new(0), Some(&recording.capture))?;
        let unequal = |name, recorded: &[u8], left: &[u8]| recorded.iter().zip(left).enumerate().filter(|(at, (recorded, left))| recorded != left && !(name == "block" && GRID.contains(at))).map(|(at, _)| (name, at as u32)).take(12).collect::<Vec<_>>();
        Ok([unequal("record", &recording.record, &left.expanded_record), unequal("block", &recording.block, &left.block)].concat())
    });
    Ok(Recorded { run: recording.run, label: recording.label, case, adjustment_is_the_updates, thresholds_recorded: recording.thresholds.is_some(), stock: stock?, owned: owned? })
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
        sweep(0..SCENES, &|case, value| case.position = listed_scene(value));
        sweep(0..SCENES, &|case, value| { case.position = RECOGNISING; case.recognised = listed_scene(value); });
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

/// The controller of the shots, its picture records and the table of capture records.
const CONTROLLER: u32 = 0x157_bdf0;
/// Stock counts a picture's offsets from 0x1f0 before its record.
const PICTURE_RECORDS: u32 = CONTROLLER + 0x1_a800;
const RECORD_START: u32 = 0x1f0;
const PICTURE_RECORD_BYTES: u32 = 464;
const CAPTURES: u32 = 0x1ee_0000;
const PICTURES: u32 = 4;
/// Counts the free buffers of a pool. The case says how many.
const FREE_BUFFERS: u32 = 0xe47188;
const FREE_COUNTS: u32 = SCRATCH + 0xa000;
const POOLS: [u32; 3] = [0x14, 0x16, 0x2b];
const EVENT_WORDS: u32 = 7;
/// The ends of the failed steps, for the owned entry.
const FAILED: u32 = SCRATCH + 0xb000;
const FACE_USE: u32 = 0xa440;

/// What the controller holds when the conditions are asked for.
#[derive(Clone, Debug, Serialize)]
struct Shots {
    picture: u32,
    /// A picture and its kind, the last one first.
    exposed: Vec<(u32, u32)>,
    begun: u32, wanted: u32, free: [u32; 3], face_use: u32,
    /// Words of each capture record by offset.
    captures: Vec<Vec<(u32, u32)>>,
    /// Words of each picture record by offset.
    records: Vec<Vec<(u32, u32)>>,
    failed: Option<u32>,
    noise: u64,
}
impl Shots {
    fn draw(dice: &mut Dice) -> Self {
        let any = |dice: &mut Dice, values: &[u32]| values[dice.below(values.len() as u32) as usize];
        let exposed = (0..1 + dice.below(4)).map(|place| (dice.below(PICTURES), if place == 0 { 1 } else { any(dice, &[1, 1, 1, 2]) })).collect::<Vec<_>>();
        let captures = (0..PICTURES).map(|_| vec![
            (0x4a8, any(dice, &[0, 0, 0, 4, 5, 6, 8])), (0x4ac, any(dice, &[0, 0, 2])), (0x4b4, any(dice, &[RECOGNISING, 0x21, 0x22, 0x23, 0x24])), (0x638, listed_scene(dice.word())), (0x4e8, dice.below(6)), (0x550, any(dice, &[0x81, 0x96, 0x97, 0x98])),
            (0x578, dice.below(3)), (0x5a0, dice.below(3)), (0x5a8, dice.below(3)), (0x5b0, dice.below(3)), (0x5c4, dice.below(3)), (0x614, any(dice, &[0, 0, 0, 1, 2])), (0x61c, any(dice, &[0, 0, 0, 1])),
            (0x640, any(dice, &[0, 1, 2, 2])), (0x710, dice.word() & !0x400), (0x1680, dice.below(4) | dice.word() << 16), (0x275c, dice.below(3)), (0x27ac, any(dice, &[0, 2])), (0x2fa0, dice.below(3)),
        ]).collect();
        let records = (0..PICTURES).map(|_| vec![(0x38c, any(dice, &[0x81, 0x81, 0x96, 0x97, 0x98])), (0x390, dice.below(3)), (0x394, dice.below(3)), (0x39c, dice.below(9))]).collect();
        Self { picture: exposed[dice.below(exposed.len() as u32) as usize].0, exposed, begun: dice.below(4), wanted: dice.below(4), free: [0; 3].map(|_| dice.below(3)), face_use: dice.below(4), captures, records, failed: None, noise: u64::from(dice.word()) }
    }
    /// The same shots with one step of the picture failed, by its end.
    fn failing(mut self, end: u32) -> Self { self.failed = Some(end); self }
}

/// The conditions of the picture and the events reached, after stock's or our own answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Answered { conditions: [u32; 2], records: Vec<u8>, captures: Vec<u8> }

impl Guest {
    fn script_buffers(&self) -> Result<()> { self.put(FREE_BUFFERS, &[0xe59f1004, 0xe7910100, 0xe12fff1e, FREE_COUNTS, FREE_COUNTS]) }
    fn place(&self, shots: &Shots) -> Result<()> {
        let mut noise = Dice::new(shots.noise);
        self.put(CONTROLLER + 0x20, &shots.exposed.iter().flat_map(|(picture, kind)| [*picture, *kind]).chain([u32::MAX, noise.word()]).collect::<Vec<_>>())?;
        self.put(CONTROLLER + 0x1f44, &[0x200 | noise.word() & 0xffff_0000, noise.word(), CAPTURES | ALIAS])?;
        self.put(CONTROLLER + 0x6170, &[shots.wanted])?;
        self.put(CONTROLLER + 0x1_a9d4, &[shots.begun])?;
        for (pool, count) in POOLS.into_iter().zip(shots.free) { self.put(FREE_COUNTS + 4 * pool, &[count])?; }
        self.bytes(ADJUSTMENT + FACE_USE, &[shots.face_use as u8])?;
        for (table, start, bytes, all) in [(CAPTURES, 0, CAPTURE_BYTES, &shots.captures), (PICTURE_RECORDS, RECORD_START, PICTURE_RECORD_BYTES, &shots.records)] {
            for (place, words) in (0u32..).zip(all) {
                let mut record = noise.bytes(bytes as usize);
                for (offset, word) in words { record[(offset - start) as usize..][..4].copy_from_slice(&word.to_le_bytes()); }
                self.bytes(table + start + bytes * place, &record)?;
            }
        }
        Ok(())
    }
    fn answer(&self, entries: &Entries, shots: &Shots) -> Result<Answered> {
        self.place(shots)?;
        let record = PICTURE_RECORDS + PICTURE_RECORD_BYTES * shots.picture;
        let mut failed = [0u32; EVENT_WORDS as usize];
        if let Some(event) = shots.failed { failed[event as usize / 32] |= 1 << (event % 32); }
        if self.role == Role::Owned {
            self.put(FAILED, &failed)?;
            let refusal = self.call(entries.conditions, &[shots.picture, FAILED])?;
            if refusal != 0 { return Err(format!("refusal {refusal}")); }
        } else {
            // Stock knows no failure. It gives our answer when the exposure is over and when the search found nothing.
            let reached = |event: u32| record + 0x328 + event / 32 * 4;
            let before = self.take(record + 0x328, 4 * EVENT_WORDS)?;
            match shots.failed {
                Some(event @ (1 | 3)) => { let word = self.word(reached(event))?; self.put(reached(event), &[word | 1 << event])?; }
                Some(0x35 | 0x3b | 0x47) => self.put((CAPTURES | ALIAS) + CAPTURE_BYTES * shots.picture + 0x275c, &[0])?,
                _ => {}
            }
            self.call(CONDITIONS, &[shots.picture])?;
            match shots.failed {
                Some(event @ (1 | 3)) => { let (now, then) = (self.word(reached(event))?, u32::from_le_bytes(before[..4].try_into().unwrap())); self.put(reached(event), &[now & !(1 << event) | then & 1 << event])?; }
                Some(0x35 | 0x3b | 0x47) => self.put((CAPTURES | ALIAS) + CAPTURE_BYTES * shots.picture + 0x275c, &[shots.captures[shots.picture as usize].iter().find(|word| word.0 == 0x275c).unwrap().1])?,
                _ => {}
            }
        }
        Ok(Answered { conditions: [self.word(record + 0x304)?, self.word(record + 0x308)?], records: self.take(PICTURE_RECORDS + RECORD_START, PICTURE_RECORD_BYTES * PICTURES)?, captures: self.take(CAPTURES, CAPTURE_BYTES * PICTURES)? })
    }
}

const DRIVE_CODES: [u32; 5] = [0, 4, 6, 5, 8];
/// Every exposure: drive, dark frame, whether this is the dark frame, exposures begun.
fn exposures() -> Vec<[u32; 4]> {
    let mut all = Vec::new();
    for drive in 0..5 { for dark_frame in 0..3 { for of_dark_frame in 0..2 { for begun in 0..5 { all.push([drive, dark_frame, of_dark_frame, begun]); } } } }
    all
}

/// Every picture read out: drive, files, faces, face detection, red-eye removal, lighting, review, dial position, recognised scene, then the use of faces.
fn read_pictures() -> Vec<([u32; 9], u32)> {
    let mut all = Vec::new();
    for drive in 0..5 { for files in 0..3 { for faces in 0..3 { for flags in 0..4 { for lighting in 0..3 { for review in 0..4 { for face_use in 0..5 { for [position, recognised] in [[0x22, 8], [RECOGNISING, 0x05], [RECOGNISING, 0x08], [RECOGNISING, 0x49]] {
        all.push(([drive, files, faces, flags & 1, flags >> 1, lighting, review, position, recognised], face_use));
    } } } } } } } }
    all
}

/// What stock's step after a readout calls and that does not bear on its answer: the screen's buffers, the messages and the traces.
const SILENCED: [u32; 12] = [0xe8f738, 0xeecd94, 0x72dc5c, 0xe88448, 0xe883f0, 0xe6da30, 0x726658, 0xeb3338, 0x75d28c, 0x73a8e0, 0xe8f8b4, 0xe755d0];
/// Answers the record of a readout, whose word at 0x68 stock calls when it is not 0.
const READOUT_RECORD: u32 = 0xeb3464;
const EMPTY: u32 = SCRATCH + 0xc000;

impl Guest {
    fn silence(&self) -> Result<()> {
        for function in SILENCED { self.put(function, &[0xe3a00000, 0xe12fff1e])?; }
        self.put(READOUT_RECORD, &[0xe59f0000, 0xe12fff1e, EMPTY])
    }
    fn readout(&self, entries: &Entries, exposure: [u32; 4]) -> Result<u32> {
        if self.role == Role::Owned { self.put(WORDS, &exposure)?; return self.call(entries.readout, &[WORDS]); }
        let [drive, dark_frame, of_dark_frame, begun] = exposure;
        self.controller()?;
        self.put(CONTROLLER + 0x1_a9d4, &[begun])?;
        for (offset, word) in [(0x4a8, DRIVE_CODES[drive as usize]), (0x4b4, 0x22), (0x640, dark_frame)] { self.put(CAPTURES + offset, &[word])?; }
        self.call(READOUT, &[0, u32::from(drive != 0), of_dark_frame, RECORD])?;
        self.word(RECORD)
    }
    /// An empty controller with one picture.
    fn controller(&self) -> Result<()> {
        self.bytes(CAPTURES, &vec![0; CAPTURE_BYTES as usize])?;
        self.bytes(PICTURE_RECORDS + RECORD_START, &vec![0; PICTURE_RECORD_BYTES as usize])?;
        self.put(CONTROLLER + 0x20, &[0, 1, u32::MAX, 0])?;
        self.put(CONTROLLER + 0x1f44, &[0, 0, CAPTURES | ALIAS])?;
        self.put(CONTROLLER + 0x1_8e64, &[0])
    }
    /// Bit 0 for the search, bit 1 for the development.
    fn read_picture(&self, entries: &Entries, picture: [u32; 9], face_use: u32) -> Result<u32> {
        self.bytes(ADJUSTMENT + FACE_USE, &[face_use as u8])?;
        let [drive, files, faces, face_detection, red_eye_removal, lighting, review, position, recognised] = picture;
        if self.role == Role::Owned {
            self.put(WORDS, &[drive, files, faces, face_detection, red_eye_removal, lighting, u32::from(review > 1), position, recognised])?;
            return self.call(entries.read, &[WORDS]);
        }
        self.controller()?;
        // The list of faces comes from the readout, which is silenced.
        self.bytes(ADJUSTMENT + 0xa015, &[0])?;
        self.put(CONTROLLER + 0x7940, &[faces])?;
        for (offset, word) in [(0x4a8, DRIVE_CODES[drive as usize]), (0x4b4, position), (0x638, recognised), (0x578, files), (0x5a0, face_detection), (0x5a8, 7), (0x644, 0), (0x2760, 7)] { self.put(CAPTURES + offset, &[word])?; }
        let record = PICTURE_RECORDS;
        for (offset, word) in [(0x204, SILENCED[0]), (0x388, lighting), (0x38c, [0x81, 0x96, 0x97, 0x98][review as usize]), (0x390, red_eye_removal)] { self.put(record + offset, &[word])?; }
        self.call(READ, &[0])?;
        let [marked, pending, developed] = [record + 0x394, CAPTURES + 0x5a8, CAPTURES + 0x2760].map(|address| self.word(address));
        let (marked, pending, developed) = (marked?, pending?, developed?);
        if marked != pending || marked > 1 || developed > 1 { return Err(format!("{READ:#x} leaves {marked} {pending} {developed}")); }
        Ok(marked | developed << 1)
    }
    /// All exposures and all read pictures.
    fn readouts(&self, entries: &Entries) -> Result<Vec<u32>> {
        exposures().into_iter().map(|exposure| self.readout(entries, exposure)).chain(read_pictures().into_iter().map(|(picture, face_use)| self.read_picture(entries, picture, face_use))).collect()
    }
}

/// What the owned entry must refuse: a word of the capture record, and the refusal.
const REFUSED: [(u32, u32, u32); 11] = [(0x4b4, 0x02, 2), (0x4b4, 0x0f, 2), (0x4b4, 0x19, 2), (0x4b4, 0x20, 2), (0x4a8, 1, 3), (0x4a8, 7, 3), (0x4a8, 3, 3), (0x4ac, 1, 4), (0x27ac, 1, 4), (0x710, 0x400, 4), (0x640, 3, 6)];
/// The service interface's flags in the controller, and their refusal.
const SERVICE: ([u32; 2], u32) = ([0x1f44, 0x1f45], 5);

impl Guest {
    /// The cases of a single picture that ours does not refuse and clear as it should.
    fn wrong_refusals(&self, entries: &Entries) -> Vec<(u32, u32, Result<u32>)> {
        let mut shots = shots(0);
        shots.captures[shots.picture as usize].iter_mut().find(|word| word.0 == 0x4a8).unwrap().1 = 0;
        let refused = |shots: &Shots, flag: Option<u32>, refusal: u32| -> (Result<u32>, bool) {
            let place = PICTURE_RECORDS + PICTURE_RECORD_BYTES * shots.picture + 0x304;
            let answer = self.place(shots).and_then(|()| flag.map_or(Ok(()), |flag| self.bytes(CONTROLLER + flag, &[1]))).and_then(|()| self.put(FAILED, &[0; EVENT_WORDS as usize]))
                .and_then(|()| self.call(entries.conditions, &[shots.picture, FAILED]));
            let right = answer == Ok(refusal) && self.take(place, 8) == Ok(vec![0; 8]);
            (answer, right)
        };
        let words = REFUSED.into_iter().map(|(offset, value, refusal)| {
            let mut shots = shots.clone();
            shots.captures[shots.picture as usize].iter_mut().find(|word| word.0 == offset).unwrap().1 = value;
            (offset, value, refused(&shots, None, refusal))
        });
        let flags = SERVICE.0.into_iter().map(|flag| (flag, 1, refused(&shots, Some(flag), SERVICE.1)));
        words.chain(flags).filter(|(_, _, (_, right))| !right).map(|(offset, value, (answer, _))| (offset, value, answer)).collect()
    }
}
const FAILURES: [Option<u32>; 9] = [None, None, None, Some(1), Some(3), Some(0x35), Some(0x3b), Some(0x47), Some(0x39)];
const DRAWN: u64 = 600_000;

#[derive(Serialize)]
struct ConditionsReport {
    compare: String, drawn: u64, with_a_failure: u64, distinct_conditions: usize, held: Vec<(u32, u64)>, differences: Vec<(Shots, [u32; 2], Result<[u32; 2]>, Vec<usize>)>,
    recorded: Vec<(String, String, bool, bool)>, refusals_wrong: Vec<(u32, u32, Result<u32>)>,
    /// Exposures and read pictures, how many answers there are, and the places of the differing ones.
    readouts: usize, readout_answers: std::collections::BTreeMap<u32, usize>, readouts_differ: Vec<(usize, u32, u32)>, faults: usize, missed: Vec<(Fault, Mutation)>, unexecuted: Vec<u32>, passed: bool,
}

fn shots(place: u64) -> Shots {
    let shots = Shots::draw(&mut Dice::new(0x1000 + place));
    match FAILURES[place as usize % FAILURES.len()] { Some(event) => shots.failing(event), None => shots }
}

fn differing(stock: &Answered, owned: &Answered) -> Vec<usize> {
    let differ = |one: &[u8], other: &[u8]| (0..one.len()).filter(|&at| one[at] != other[at]).take(8).collect::<Vec<_>>();
    differ(&stock.records, &owned.records).into_iter().chain(differ(&stock.captures, &owned.captures).into_iter().map(|at| at + 0x10000)).collect()
}

/// A recorded picture: stock's conditions, set again from the recorded words, are the recorded ones.
fn recorded_conditions(guest: &Guest, entries: &Entries, path: &PathBuf, label: &str) -> Result<bool> {
    let run: serde_json::Value = serde_json::from_slice(&read(path)?).map_err(|error| error.to_string())?;
    let sample = run["samples"].as_array().and_then(|samples| samples.iter().find(|sample| sample["label"] == label)).ok_or("no such label")?;
    let bytes = |address: u32| -> Result<Vec<u8>> {
        let text = sample["reads"].as_array().and_then(|reads| reads.iter().find(|read| read["address"] == format!("{:#x}", address | ALIAS))).and_then(|read| read["bytes"].as_str()).ok_or_else(|| format!("{address:#x} is not recorded"))?;
        (0..text.len() / 2).map(|at| u8::from_str_radix(&text[2 * at..2 * at + 2], 16).map_err(|error| error.to_string())).collect()
    };
    let (capture, records) = (bytes(RECORDED_CAPTURE)?, bytes(PICTURE_RECORDS)?);
    guest.put(CONTROLLER + 0x20, &[0, 1, u32::MAX, 0])?;
    guest.put(CONTROLLER + 0x1f44, &[0, 0, CAPTURES | ALIAS])?;
    guest.put(CONTROLLER + 0x6170, &[1])?;
    guest.bytes(CAPTURES, &capture)?;
    let span = RECORD_START..RECORD_START + PICTURE_RECORD_BYTES;
    guest.bytes(PICTURE_RECORDS + RECORD_START, &records[span.start as usize..span.end as usize])?;
    guest.put(CONTROLLER + 0x1_a9d4, &[1])?;
    let given = guest.take(PICTURE_RECORDS + RECORD_START, PICTURE_RECORD_BYTES)?;
    guest.put(FAILED, &[0; EVENT_WORDS as usize])?;
    match guest.role { Role::Stock => guest.call(CONDITIONS, &[0])?, Role::Owned => guest.call(entries.conditions, &[0, FAILED])? };
    Ok(guest.take(PICTURE_RECORDS + RECORD_START, PICTURE_RECORD_BYTES)? == given)
}

/// Compares the conditions of a picture with stock's.
fn conditions(arguments: &[PathBuf]) -> Result<bool> {
    let [kernel0, image4, image5, plain, payload, develop, compare, _, output, recordings @ ..] = arguments else { return Err(USAGE.into()) };
    let stock = [(kernel0, KERNEL0), (image4, IMAGE4), (image5, IMAGE5), (plain, PLAIN)].into_iter().map(|(path, image)| Ok((image.base, pinned(path, image.digest)?))).collect::<Result<Vec<_>>>()?;
    let real = adjustment(&pinned(payload, PAYLOAD_DIGEST)?, 0);
    let (develop, compare) = (read(develop)?, read(compare)?);
    let images = Images { stock, owned: [Elf::parse(&develop)?, Elf::parse(&compare)?] };
    let entries = images.entries()?;
    let open = |role, mutation, observed| -> Result<Guest> { let guest = Guest::open(&images, role, mutation, observed)?; guest.adjust(&real)?; guest.script_buffers()?; Ok(guest) };

    let next = AtomicU64::new(0);
    let run = || -> Result<_> {
        let guests = [open(Role::Stock, None, false)?, open(Role::Owned, None, false)?];
        let (mut held, mut distinct, mut differences) = ([0u64; 64], BTreeSet::new(), Vec::new());
        loop {
            let from = next.fetch_add(512, Ordering::Relaxed);
            if from >= DRAWN || differences.len() >= 5 { return Ok((held, distinct, differences)); }
            for place in from..(from + 512).min(DRAWN) {
                let shots = shots(place);
                let expected = guests[0].answer(&entries, &shots).map_err(|error| format!("stock: {error}: {shots:?}"))?;
                let bits = u64::from(expected.conditions[0]) | u64::from(expected.conditions[1]) << 32;
                for (condition, count) in held.iter_mut().enumerate() { *count += bits >> condition & 1; }
                distinct.insert(bits);
                match guests[1].answer(&entries, &shots) {
                    Ok(owned) if owned == expected => {}
                    Ok(owned) => differences.push((shots, expected.conditions, Ok(owned.conditions), differing(&expected, &owned))),
                    Err(error) => differences.push((shots, expected.conditions, Err(error), Vec::new())),
                }
            }
        }
    };
    let (mut held, mut distinct, mut differences) = ([0u64; 64], BTreeSet::new(), Vec::new());
    std::thread::scope(|scope| -> Result<()> {
        let handles: Vec<_> = (0..threads()).map(|_| scope.spawn(run)).collect();
        for handle in handles { let found = handle.join().unwrap()?; for (all, one) in held.iter_mut().zip(found.0) { *all += one; } distinct.extend(found.1); differences.extend(found.2); }
        Ok(())
    })?;

    let observed = open(Role::Owned, None, true)?;
    let refusals_wrong = observed.wrong_refusals(&entries);
    let recorded = recordings.chunks_exact(2).map(|pair| {
        let label = pair[1].to_str().ok_or("a label")?;
        Ok((sha256(&read(&pair[0])?), label.to_owned(), recorded_conditions(&open(Role::Stock, None, false)?, &entries, &pair[0], label)?, recorded_conditions(&open(Role::Owned, None, false)?, &entries, &pair[0], label)?))
    }).collect::<Result<Vec<_>>>()?;

    const TRIED: u64 = 4000;
    let stock = open(Role::Stock, None, false)?;
    let expected: Vec<_> = (0..TRIED).map(|place| { let shots = shots(place); stock.answer(&entries, &shots).map(|answer| (shots, answer)) }).collect::<Result<_>>()?;
    for (shots, _) in &expected { observed.answer(&entries, shots)?; }
    stock.silence()?;
    let (readouts, owned_readouts) = (stock.readouts(&entries)?, observed.readouts(&entries)?);
    let readouts_differ: Vec<_> = (0..readouts.len()).filter(|&at| readouts[at] != owned_readouts[at]).map(|at| (at, readouts[at], owned_readouts[at])).take(20).collect();
    let mut readout_answers = std::collections::BTreeMap::new();
    for answer in &readouts { *readout_answers.entry(*answer).or_default() += 1; }
    let executed = &unsafe { &*observed.context.seen.get() }.executed;
    let symbols = |name: &str| images.owned[1].symbols.get(name).copied();
    let first = symbols(CONDITIONS_ENTRY).ok_or("no entry")?;
    let words: Vec<(u32, u32)> = images.owned[1].sections.iter().flat_map(|(base, bytes)| bytes.chunks_exact(4).enumerate().map(move |(index, word)| (base + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap())))).collect();
    let trials: Vec<_> = words.iter().filter(|(address, _)| executed.contains(address)).filter_map(|&(address, word)| fault(word).map(|(fault, word)| (fault, Mutation { address, word }))).collect();
    let unexecuted = words.iter().filter(|(address, word)| *address >= first && *address < first + 0x1000 && !executed.contains(address) && fault(*word).is_some()).map(|word| word.0).collect();
    let next = AtomicU64::new(0);
    let missed = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads()).map(|_| scope.spawn(|| {
            let mut missed = Vec::new();
            while let Some(trial) = trials.get(next.fetch_add(1, Ordering::Relaxed) as usize) {
                if open(Role::Owned, Some(trial.1), false).is_ok_and(|guest| expected.iter().all(|(shots, answer)| guest.answer(&entries, shots).as_ref() == Ok(answer)) && guest.wrong_refusals(&entries).is_empty() && guest.readouts(&entries).as_ref() == Ok(&readouts)) { missed.push(*trial); }
            }
            missed
        })).collect();
        handles.into_iter().flat_map(|handle| handle.join().unwrap()).collect::<Vec<_>>()
    });
    let passed = differences.is_empty() && readouts_differ.is_empty() && refusals_wrong.is_empty() && recorded.iter().all(|run| run.2 && run.3);
    let report = ConditionsReport {
        compare: sha256(&compare), drawn: DRAWN, with_a_failure: DRAWN / FAILURES.len() as u64 * FAILURES.iter().flatten().count() as u64, distinct_conditions: distinct.len(),
        held: (0..).zip(held).filter(|condition| condition.1 != 0).collect(), differences, recorded, refusals_wrong, readouts: readouts.len(), readout_answers, readouts_differ, faults: trials.len(), missed, unexecuted, passed,
    };
    write(output, &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(passed)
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
    if arguments.first().is_some_and(|first| first.as_os_str() == "conditions") { return conditions(&arguments[1..]); }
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
