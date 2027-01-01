//! What the replays of owned drivers against stock share: guest words, a link's sections and one-word faults.
use crate::files::read;
use fujimod_emulator_cpu::{Access, Cpu, Hook, HookRange, Register, arm};
use std::{collections::{BTreeMap, BTreeSet}, ffi::c_void, path::Path, sync::Mutex};

type Result<T, E = String> = std::result::Result<T, E>;
pub const UNDEFINED: u32 = 0xe7f0def0;
const NOP: u32 = 0xe320f000;

pub fn set(cpu: &dyn Cpu, register: Register, value: u32) -> Result<()> { cpu.write_register(register, &value.to_le_bytes()) }
pub fn get(cpu: &dyn Cpu, register: Register) -> Result<u32> {
    let mut bytes = [0; 4];
    cpu.read_register(register, &mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}
pub fn words(cpu: &dyn Cpu, address: u32, bytes: usize) -> Result<Vec<u32>> {
    let mut buffer = vec![0; bytes];
    cpu.read_memory(u64::from(address), &mut buffer)?;
    Ok(buffer.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect())
}
pub fn put(cpu: &dyn Cpu, address: u32, words: &[u32]) -> Result<()> {
    cpu.write_memory(u64::from(address), &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>())
}

pub fn on_threads<T: Send>(count: usize, run: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let threads = std::thread::available_parallelism().map_or(1, |count| count.get().min(12));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut done: Vec<(usize, T)> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..threads).map(|_| scope.spawn(|| {
            let mut done = Vec::new();
            loop {
                let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if index >= count { return done; }
                done.push((index, run(index)));
            }
        })).collect();
        threads.into_iter().flat_map(|thread| thread.join().unwrap()).collect()
    });
    done.sort_by_key(|(index, _)| *index);
    done.into_iter().map(|(_, result)| result).collect()
}

/// Stock's variables: RAM after its tables.
const VARIABLES: std::ops::Range<u32> = 0x82_0000..0x100_0000;
/// The first value of each address and whether another one came.
type Values = BTreeMap<u32, (u32, bool)>;

/// What functions of stock's did in all runs: the instructions they ran and the variables they read.
#[derive(Default)]
pub struct Coverage(Mutex<(Values, BTreeSet<u32>)>);
/// Adds what one guest did when it is dropped. It has to live until the guest's last run.
pub struct Watched<'a> { coverage: &'a Coverage, cpu: *const dyn Cpu, code: &'a [(u32, u32)], values: Values, ran: BTreeSet<u32> }
impl Coverage {
    pub fn watch<'a>(&'a self, cpu: &(dyn Cpu + 'static), code: &'a [(u32, u32)]) -> Result<Box<Watched<'a>>> {
        let mut watched = Box::new(Watched { coverage: self, cpu, code, values: Values::new(), ran: BTreeSet::new() });
        let data = (&raw mut *watched).cast();
        for (start, end) in code { unsafe { cpu.install_hook(Hook::Instruction { callback: ran, data, range: HookRange::Inclusive { begin: u64::from(*start), end: u64::from(end - 1) } })? }; }
        unsafe { cpu.install_hook(Hook::Memory { callback: noted, data, read: true, write: false, range: HookRange::All })? };
        Ok(watched)
    }
    /// The words no run reached, by stretches: instructions, and the constants between them.
    pub fn never_ran(&self, code: &[(u32, u32)]) -> Vec<String> {
        let ran = &self.0.lock().unwrap().1;
        let mut stretches: Vec<(u32, u32)> = Vec::new();
        for at in code.iter().flat_map(|(start, end)| (*start..*end).step_by(4)).filter(|at| !ran.contains(at)) {
            match stretches.last_mut() { Some((_, end)) if *end == at => *end += 4, _ => stretches.push((at, at + 4)) }
        }
        stretches.into_iter().map(|(start, end)| format!("{start:x}..{end:x}")).collect()
    }
    /// How many variables were read, and those with one value. Such a one may decide a branch no run took.
    pub fn never_varied(&self) -> (usize, Vec<String>) {
        let values = &self.0.lock().unwrap().0;
        (values.len(), values.iter().filter(|(_, (_, varied))| !varied).map(|(at, (value, _))| format!("{at:x} is {value:x}")).collect())
    }
}
impl Drop for Watched<'_> {
    fn drop(&mut self) {
        let mut all = self.coverage.0.lock().unwrap();
        all.1.append(&mut self.ran);
        for (at, (value, varied)) in std::mem::take(&mut self.values) {
            let seen = all.0.entry(at).or_insert((value, false));
            seen.1 |= varied || seen.0 != value;
        }
    }
}
unsafe fn ran(address: u64, _: u32, data: *mut c_void) { unsafe { &mut *data.cast::<Watched<'_>>() }.ran.insert(address as u32); }
unsafe fn noted(_: Access, address: u64, size: i32, _: i64, data: *mut c_void) {
    let watched = unsafe { &mut *data.cast::<Watched<'_>>() };
    let cpu = unsafe { &*watched.cpu };
    let address = address as u32 & 0x3fff_ffff;
    if !VARIABLES.contains(&address) || !get(cpu, arm::PC).is_ok_and(|pc| watched.code.iter().any(|(start, end)| (*start..*end).contains(&pc))) { return; }
    let mut bytes = [0; 4];
    if cpu.read_memory(u64::from(address), &mut bytes[..size.clamp(1, 4) as usize]).is_err() { return; }
    let value = u32::from_le_bytes(bytes);
    let seen = watched.values.entry(address).or_insert((value, false));
    seen.1 |= seen.0 != value;
}

/// The word with its conditional branch inverted, or its store or call dropped.
pub fn fault(word: u32) -> Option<u32> {
    let (condition, base) = (word >> 28, word >> 16 & 15);
    if condition == 15 { return None; }
    let single = word & 0x0c100000 == 0x04000000 && word & 0x02000010 != 0x02000010;
    let half_or_double = word & 0x0e1000f0 == 0x000000b0 || word & 0x0e1000f0 == 0x000000f0;
    let multiple = word & 0x0e100000 == 0x08000000;
    if (single || half_or_double || multiple) && base != 13 { return Some(NOP); }
    if word & 0x0f000000 == 0x0b000000 || word & 0x0ffffff0 == 0x012fff30 { return Some(NOP); }
    (word & 0x0f000000 == 0x0a000000 && condition != 14).then_some(word ^ 1 << 28)
}

/// The allocated program sections of a 32-bit little-endian ELF. Refused: one outside `extents`.
pub fn sections(bytes: &[u8], extents: &[(u32, u32)]) -> Result<Vec<(u32, Vec<u8>)>> {
    let word = |at: usize| bytes.get(at..at + 4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).ok_or("short ELF");
    if bytes.get(..6) != Some(b"\x7fELF\x01\x01".as_slice()) { return Err("not a 32-bit little-endian ELF".into()); }
    let (table, count) = (word(32)? as usize, (word(48)? & 0xffff) as usize);
    let mut found = Vec::new();
    for header in (0..count).map(|index| table + 40 * index) {
        if word(header + 4)? == 1 && word(header + 8)? & 2 != 0 {
            let (address, offset, size) = (word(header + 12)?, word(header + 16)? as usize, word(header + 20)? as usize);
            if size == 0 { continue; }
            if !extents.iter().any(|(start, end)| *start <= address && address + size as u32 <= *end) { return Err(format!("the link leaves its extents at {address:#x}")); }
            found.push((address, bytes.get(offset..offset + size).ok_or("section leaves the ELF")?.to_vec()));
        }
    }
    Ok(found)
}

/// The names of a 32-bit ELF with their addresses.
pub fn symbols(bytes: &[u8]) -> Result<Vec<(String, u32)>> {
    let word = |at: usize| bytes.get(at..at + 4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).ok_or("short ELF");
    let (table, count) = (word(32)? as usize, (word(48)? & 0xffff) as usize);
    let mut found = Vec::new();
    for header in (0..count).map(|index| table + 40 * index) {
        if word(header + 4)? != 2 { continue; }
        let (offset, size) = (word(header + 16)? as usize, word(header + 20)? as usize);
        let names = word(table + 40 * word(header + 24)? as usize + 16)? as usize;
        for symbol in (offset..offset + size).step_by(16) {
            let name = bytes.get(names + word(symbol)? as usize..).ok_or("short ELF")?;
            let name = name.split(|byte| *byte == 0).next().unwrap_or_default();
            found.push((String::from_utf8_lossy(name).into_owned(), word(symbol + 4)?));
        }
    }
    Ok(found)
}

/// The words at which the guest differs from a recording's dump of the emulator's memory at its end, with the guest's
/// value and the dump's. `None` if the recording has no dump of one of the ranges.
pub fn state_differences(cpu: &dyn Cpu, recording: &Path, ranges: &[(u32, usize)]) -> Result<Option<Vec<[u32; 3]>>> {
    let mut found = Vec::new();
    for (address, bytes) in ranges {
        let file = recording.join(format!("windows/000-{:08x}.bin", address | 0x4000_0000));
        if !file.exists() { return Ok(None); }
        let dump = read(&file)?;
        if dump.len() != *bytes { return Ok(None); }
        let dumped = dump.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().unwrap()));
        found.extend(words(cpu, *address, *bytes)?.into_iter().zip(dumped).zip((*address..).step_by(4)).filter(|((ours, dumped), _)| ours != dumped).map(|((ours, dumped), at)| [at, ours, dumped]));
    }
    Ok(Some(found))
}
