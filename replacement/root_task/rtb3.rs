use core::ptr::{addr_of, read_volatile};
use core::sync::atomic::{fence, AtomicU32, Ordering::{Relaxed, Release, SeqCst}};

const HEADER_WORDS: usize = 32;
const ROW_WORDS: usize = 12;
const CAPACITY: usize = 128;
const WORDS: usize = HEADER_WORDS + CAPACITY * ROW_WORDS;
const TICK: *const u32 = 0x400c_0800 as *const u32;
const BUILD: *const u32 = 0x00ac_a410 as *const u32;
const MAGIC: u32 = 0x3342_5452;
const FOLD_PRIME: u32 = 0x0100_0193;

#[derive(Clone, Copy, Eq, PartialEq)]
#[repr(u8)]
pub enum Site {
    PlatformInit = 1, RuntimeInit, Mark, InstallTable, CreateResource, CreateWorkers,
    Init676054, Init662e48, Init665224, Init649070, Init6490dc, CheckedInitA, CheckedInitB,
    Init69f204, Init656788, Init7262cc, InstallDescriptor, Init6a5634, ConfigWrite, Mode,
    ConfigQuery, Init6a564c, Init6a5c08, Init6568ec, SubmitLater, RegisterCallback, Cleanup,
}

#[repr(C, align(32))]
pub struct Receipt {
    words: [AtomicU32; WORDS],
}

#[no_mangle]
#[used]
#[link_section = ".data.rtb3"]
pub static XM1_RTB3: Receipt = Receipt { words: [const { AtomicU32::new(0) }; WORDS] };

#[no_mangle]
#[used]
#[link_section = ".rtb3.challenge"]
pub static XM1_RTB3_CHALLENGE: [u32; 4] = [0; 4];

pub enum Marker {
    Written { count: u32, slot: u32, tick: u32 },
    Disabled(u32),
    Full(u32),
}

#[inline(always)]
fn word(index: usize) -> &'static AtomicU32 {
    let address = addr_of!(XM1_RTB3).expose_provenance() | 0x4000_0000;
    // SAFETY: bit 30 aliases the reserved DRAM interval.
    unsafe { &*((address as *const AtomicU32).add(index)) }
}

#[inline(always)]
fn row(index: usize, offset: usize) -> &'static AtomicU32 { word(HEADER_WORDS + index * ROW_WORDS + offset) }

#[inline(always)]
fn tick() -> u32 {
    // SAFETY: loader A publishes the core-0 tick word before dispatching Root104.
    unsafe { read_volatile(TICK) }
}

#[inline(always)]
fn fold(seed: u32, words: impl IntoIterator<Item = u32>) -> u32 {
    words.into_iter().fold(seed, |state, value| (state ^ value).wrapping_mul(FOLD_PRIME))
}

#[inline(always)]
fn header_seal() -> u32 {
    (0..19).fold(fold(0x811c_9dc5, [0x48]), |state, offset| fold(state, [word(offset).load(Relaxed)])) | 0x8000_0000
}

#[inline(always)]
fn progress_seal() -> u32 {
    (20..31).fold(fold(word(19).load(Relaxed), [0x50]), |state, offset| fold(state, [word(offset).load(Relaxed)])) | 0x8000_0000
}

#[inline(always)]
fn intent_seal(index: usize) -> u32 {
    (0..6).fold(fold(word(19).load(Relaxed), [0x49]), |state, offset| fold(state, [row(index, offset).load(Relaxed)])) | 0x8000_0000
}

#[inline(always)]
fn result_seal(index: usize, kind: u32) -> u32 {
    let state = (0..11).fold(fold(word(19).load(Relaxed), [0x52, kind]), |state, offset| fold(state, [row(index, offset).load(Relaxed)]));
    (kind << 28) | (state & 0x0fff_ffff)
}

#[inline(always)]
fn begin_change() {
    word(31).store(0, Release);
    fence(SeqCst);
}

#[inline(always)]
fn end_change() { word(31).store(progress_seal(), Release); }

#[inline(always)]
fn saturate(index: usize) { word(index).store(word(index).load(Relaxed).saturating_add(1), Relaxed); }

fn reject(ordinal: u32, lost: bool) {
    if word(31).load(Relaxed) == 0 { return; }
    begin_change();
    saturate(if lost { 22 } else { 23 });
    if word(24).load(Relaxed) == 0 { word(24).store(ordinal, Relaxed); }
    end_change();
}

#[inline(never)]
pub fn begin() {
    if word(31).load(Relaxed) != 0 {
        reject(1, false);
        return;
    }
    fence(SeqCst);
    let values = [
        MAGIC, 3, 128, 48, 128, 6272, 0, 104,
        // SAFETY: the stage writes the bank record before the Root body is dispatched.
        unsafe { read_volatile(BUILD) },
        0x400c_0800, 0xfff9_1000, 100,
    ];
    for (index, value) in values.into_iter().enumerate() { word(index).store(value, Relaxed); }
    for index in 0..4 {
        // SAFETY: the stage patches this immutable file-backed challenge before building the bank record.
        word(12 + index).store(unsafe { read_volatile(addr_of!(XM1_RTB3_CHALLENGE).cast::<u32>().add(index)) }, Relaxed);
    }
    for (index, value) in [0x00ad_0000, 1, 124].into_iter().enumerate() { word(16 + index).store(value, Relaxed); }
    word(19).store(header_seal(), Release);
    let entry_tick = tick();
    word(26).store(entry_tick, Relaxed);
    word(27).store(entry_tick, Relaxed);
    end_change();
}

fn expected_site(ordinal: u32) -> Option<Site> {
    use Site::*;
    Some(match ordinal {
        1..=4 => [PlatformInit, RuntimeInit, Mark, InstallTable][(ordinal - 1) as usize],
        5..=101 => CreateResource,
        102..=109 => [CreateWorkers, Init676054, Init662e48, Init665224, Init649070,
            Init6490dc, CheckedInitA, CheckedInitB][(ordinal - 102) as usize],
        110..=116 => [Init69f204, Init656788, Init7262cc, InstallDescriptor, Init6a5634,
            ConfigWrite, Mode][(ordinal - 110) as usize],
        117..=124 => {
            if row(115, 7).load(Relaxed) != 0 {
                *[SubmitLater, RegisterCallback, Mark, Cleanup].get((ordinal - 117) as usize)?
            } else if ordinal == 117 {
                ConfigQuery
            } else {
                let writes = row(116, 7).load(Relaxed) != 0;
                if writes && ordinal <= 121 { ConfigWrite } else {
                    *[Init6a564c, Init6a5c08, Init6568ec]
                        .get((ordinal - if writes { 122 } else { 118 }) as usize)?
                }
            }
        }
        _ => return None,
    })
}

fn argument_count(site: Site) -> usize {
    use Site::*;
    match site {
        Mark | InstallTable | Init6490dc | InstallDescriptor | ConfigQuery | Cleanup => 1,
        CreateResource => 2,
        ConfigWrite => 3,
        RegisterCallback => 4,
        _ => 0,
    }
}

#[inline(never)]
pub fn intent0(site: Site) { intent(site, &[]); }

#[inline(never)]
pub fn intent1(site: Site, a: u32) { intent(site, &[a]); }

#[inline(never)]
pub fn intent2(site: Site, a: u32, b: u32) { intent(site, &[a, b]); }

#[inline(never)]
pub fn intent3(site: Site, a: u32, b: u32, c: u32) { intent(site, &[a, b, c]); }

pub fn intent(site: Site, arguments: &[u32]) {
    if word(31).load(Relaxed) == 0 || word(22).load(Relaxed) != 0 || word(23).load(Relaxed) != 0 { return; }
    let published = word(20).load(Relaxed);
    let ordinal = published.saturating_add(1);
    if ordinal > CAPACITY as u32 { reject(ordinal, true); return; }
    if word(21).load(Relaxed) != published || word(25).load(Relaxed) != 0
        || expected_site(ordinal) != Some(site) || arguments.len() != argument_count(site)
    {
        reject(ordinal, false);
        return;
    }
    let index = published as usize;
    begin_change();
    let op = if site == Site::Mark { 2 } else { 1 };
    row(index, 0).store(ordinal | ((site as u32) << 8) | (op << 16) | ((arguments.len() as u32) << 24), Relaxed);
    for (offset, value) in arguments.iter().enumerate() { row(index, 1 + offset).store(*value, Relaxed); }
    let pre = tick();
    row(index, 5).store(pre, Relaxed);
    row(index, 6).store(intent_seal(index), Release);
    word(20).store(ordinal, Relaxed);
    word(27).store(pre, Relaxed);
    if site == Site::Cleanup { word(25).store(4, Relaxed); }
    end_change();
}

fn finish(site: Site, kind: u32, raw: u32, out: u32, aux: u32, stop: u32) {
    if word(31).load(Relaxed) == 0 || word(22).load(Relaxed) != 0 || word(23).load(Relaxed) != 0 { return; }
    let published = word(20).load(Relaxed);
    let completed = word(21).load(Relaxed);
    if published != completed + 1 || published == 0 { reject(published, false); return; }
    let index = completed as usize;
    if (row(index, 0).load(Relaxed) >> 8) as u8 != site as u8
        || row(index, 6).load(Relaxed) != intent_seal(index)
    {
        reject(published, false);
        return;
    }
    begin_change();
    row(index, 7).store(raw, Relaxed);
    row(index, 8).store(out, Relaxed);
    let post = tick();
    row(index, 9).store(post, Relaxed);
    row(index, 10).store(aux, Relaxed);
    row(index, 11).store(result_seal(index, kind), Release);
    word(21).store(published, Relaxed);
    word(27).store(post, Relaxed);
    if stop != 0 { word(25).store(stop, Relaxed); }
    end_change();
}

pub fn handback(site: Site) {
    finish(site, 1, 0, 0, 0, if site == Site::Init6568ec { 3 } else { 0 });
}

pub fn raw(site: Site, result: u32) {
    let stop = match site {
        Site::CheckedInitA if result != 0 => 1,
        Site::CheckedInitB if result != 0 => 2,
        Site::Cleanup => 5,
        _ => 0,
    };
    finish(site, 2, result, 0, 0, stop);
}

#[inline(never)]
pub fn registration(result: u32, token: u32) { finish(Site::RegisterCallback, 3, result, token, 0, 0); }

pub fn marker(marker: Marker) {
    match marker {
        Marker::Written { count, slot, tick } => finish(Site::Mark, 4, count, slot, tick, 0),
        Marker::Disabled(enabled) => finish(Site::Mark, 5, 0, 0, enabled, 0),
        Marker::Full(count) => finish(Site::Mark, 6, 0, 0, count, 0),
    }
}

