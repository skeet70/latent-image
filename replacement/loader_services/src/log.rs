//! The kernel log: rings of 16-byte records, one in each loader's data and one that both cores share.

#[cfg(feature = "domain-a")]
use crate::target::{call_hook, copy_bytes, load_byte, masked, own_task};
use crate::target::{current_task, load, load_half, store, store_half, tick, timer_elapsed, timer_reload, Address, CORE, DATA};

/// 1 while records are kept.
const ENABLED: Address = Address(DATA + 0x177c);
/// Called with the shared ring and each new record, or 0.
#[cfg(feature = "domain-a")]
const HOOK: Address = Address(DATA + 0x167c);
const OWN: Ring = Ring(Address(DATA + 0x1_5980));
const SHARED: Ring = Ring(Address(0x400a_0800));

const RECORDS: u32 = 0x1ffc;
const RECORD_BYTES: u32 = 16;
const HEADER_BYTES: u32 = 0x34;
#[cfg(feature = "domain-a")]
const RING_BYTES: u32 = HEADER_BYTES + RECORDS * RECORD_BYTES;
const VERSION: &[u8; 20] = b"syslog Ver 2.3     \0";
/// `sub` of [`Kind::Report`] beyond this is not recorded, and neither is 0.
#[cfg(feature = "domain-a")]
const LAST_REPORT: u32 = 79;

#[derive(Clone, Copy)]
enum Kind {
    Note = 0,
    Exception = 1,
    #[cfg(feature = "domain-a")]
    Report = 9,
    #[cfg(feature = "domain-a")]
    Trace = 0x0f,
    #[cfg(feature = "domain-a")]
    Text = 0x62,
    #[cfg(feature = "domain-a")]
    Pair = 0x71,
    #[cfg(feature = "domain-a")]
    Name = 0x72,
    #[cfg(feature = "domain-a")]
    OtherPair = 0x81,
}

type Record = [u32; 4];

#[inline(always)]
fn record(kind: Kind, sub: u8, half: u16, words: [u32; 3]) -> Record {
    [kind as u32 | u32::from(sub) << 8 | u32::from(half) << 16, words[0], words[1], words[2]]
}

#[derive(Clone, Copy)]
struct Ring(Address);

impl Ring {
    const RELOAD: u32 = 0x1a;
    const INDEX: u32 = 0x1e;
    #[cfg(feature = "domain-a")]
    const FIRST_REPORT: u32 = 0x24;

    fn at(self, offset: u32) -> Address {
        Address(self.0 .0 + offset)
    }

    fn record(self, index: u16) -> Address {
        self.at(HEADER_BYTES + u32::from(index) * RECORD_BYTES)
    }

    fn index(self) -> u16 {
        load_half(self.at(Self::INDEX))
    }

    fn write(at: Address, record: &Record) {
        for (word, value) in (0..).step_by(4).zip(record) {
            store(Address(at.0 + word), *value);
        }
    }

    fn start(self, owner: u32) {
        for (offset, text) in (0..).step_by(4).zip(VERSION.chunks_exact(4)) {
            store(self.at(offset), u32::from_le_bytes([text[0], text[1], text[2], text[3]]));
        }
        store(self.at(0x14), 0x20f1_1234);
        store(self.at(0x18), 10 | 3000 << 16);
        store(self.at(0x1c), RECORDS);
        store(self.at(0x20), owner);
        for offset in (0x24..HEADER_BYTES + RECORDS * RECORD_BYTES).step_by(4) {
            store(self.at(offset), 0);
        }
    }

    #[inline(never)]
    fn advance(self) {
        let next = self.index().wrapping_add(1);
        let next = if u32::from(next) >= RECORDS { 0 } else { next };
        store_half(self.at(Self::INDEX), next);
        Self::write(self.record(next), &[0; 4]);
    }

    fn append(self, record: &Record) {
        Self::write(self.record(self.index()), record);
        self.advance();
    }
}

fn enabled() -> bool {
    load(ENABLED) == 1
}

/// The caller masks interrupts.
#[cfg(feature = "domain-a")]
#[inline(never)]
fn share(record: &Record) {
    let at = SHARED.record(SHARED.index());
    Ring::write(at, record);
    let hook = load(HOOK);
    if hook != 0 {
        call_hook(hook, SHARED.0, at);
    }
    SHARED.advance();
}

/// `0x41354`: 0 empties both rings and enables the log, and any other phase notes the tick timer's reload.
#[no_mangle]
#[link_section = ".log.start"]
extern "C" fn xm1_log_start(phase: u32) {
    if phase == 0 {
        store(ENABLED, 1);
        OWN.start(CORE);
        SHARED.start(2);
    } else {
        store_half(OWN.at(Ring::RELOAD), timer_reload() as u16);
        store_half(SHARED.at(Ring::RELOAD), timer_reload() as u16);
    }
}

/// `0x415a0`.
#[no_mangle]
#[link_section = ".log.note"]
extern "C" fn xm1_log_note(sub: u32, half: u32, word: u32) {
    if enabled() {
        OWN.append(&record(Kind::Note, sub as u8, half as u16, [word, tick(), timer_elapsed()]));
    }
}

/// `0x41668`.
#[no_mangle]
#[link_section = ".log.exception"]
extern "C" fn xm1_log_exception(kind: u32, pc: u32) {
    if enabled() {
        OWN.append(&record(Kind::Exception, kind as u8, current_task() as u16, [pc, tick(), timer_elapsed()]));
    }
}

/// `0x41548`.
#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".log.set_hook"]
extern "C" fn xm1_log_set_hook(hook: u32) {
    store(HOOK, hook);
}

/// `0x41a34`: a failed service with its object and result. The first one stays in the ring's header.
#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".log.report"]
extern "C" fn xm1_log_report(service: u32, object: u32, result: u32) {
    if !(1..=LAST_REPORT).contains(&service) {
        return;
    }
    masked(|| {
        if enabled() {
            let record = record(Kind::Report, service as u8, object as u16, [result & 0xffff | own_task() << 16, tick(), timer_elapsed()]);
            share(&record);
            if load(SHARED.at(Ring::FIRST_REPORT)) == 0 {
                Ring::write(SHARED.at(Ring::FIRST_REPORT), &record);
            }
        }
    });
}

/// `0x41c8c`.
#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".log.trace"]
extern "C" fn xm1_log_trace(_: u32, word: u32, high: u32, low: u32) {
    masked(|| {
        if enabled() {
            share(&record(Kind::Trace, own_task() as u8, timer_elapsed() as u16, [word, low & 0xffff | high << 16, tick()]));
        }
    });
}

/// `0x41f70`: the first 14 characters of a zero-terminated text.
#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".log.text"]
extern "C" fn xm1_log_text(text: Address) {
    masked(|| {
        if enabled() {
            let mut record = record(Kind::Text, own_task() as u8, 0, [0; 3]);
            read_text(text, &mut record, 2);
            share(&record);
        }
    });
}

/// `0x4208c`.
#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".log.pair"]
extern "C" fn xm1_log_pair(first: u32, second: u32) {
    timed(Kind::Pair, first, second);
}

/// `0x422d8`.
#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".log.other_pair"]
extern "C" fn xm1_log_other_pair(first: u32, second: u32) {
    timed(Kind::OtherPair, first, second);
}

/// `0x42188`: the first 8 characters of a zero-terminated name. Stock leaves stack bytes behind a shorter one.
#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".log.name"]
extern "C" fn xm1_log_name(name: Address) {
    let mut characters = [0; 2];
    read_text(name, &mut characters, 0);
    timed(Kind::Name, characters[0], characters[1]);
}

#[cfg(feature = "domain-a")]
#[inline(never)]
fn timed(kind: Kind, first: u32, second: u32) {
    masked(|| {
        if enabled() {
            share(&record(kind, own_task() as u8, timer_elapsed() as u16, [tick(), first, second]));
        }
    });
}

/// Fills `words`, zero from byte `first` on, with the text's characters.
#[cfg(feature = "domain-a")]
#[inline(never)]
fn read_text(text: Address, words: &mut [u32], first: u32) {
    let mut at = first;
    while let Some(word) = words.get_mut((at / 4) as usize) {
        match load_byte(Address(text.0 + at - first)) {
            0 => return,
            character => *word |= u32::from(character) << (8 * (at % 4)),
        }
        at += 1;
    }
}

/// `0x423d4`.
#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".log.copy"]
extern "C" fn xm1_log_copy(to: Address) {
    copy_bytes(to, SHARED.0, RING_BYTES);
}

/// `0x423f4`.
#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".log.enable"]
extern "C" fn xm1_log_enable(on: u32) {
    store(ENABLED, u32::from(on == 1));
}
