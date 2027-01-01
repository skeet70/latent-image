//! C's bank as the interface reads it and asks for changes. The interface has the same layout.

use core::cell::UnsafeCell;
use core::sync::atomic::{fence, AtomicU32, Ordering::{Relaxed, Release}};
use xm1_settings_file::record::{EntryIndex, BANK_ENTRIES, NAME_BYTES};
use xm1_settings_keeper::{EntryName, Reply, Request, Shown};

const VERSION: u8 = 1;

#[repr(C)]
struct Words {
    /// Verb in bits 8 to 15, entry in bits 0 to 7. The interface sets it, the unit clears it.
    request: AtomicU32,
    reply: AtomicU32,
    /// Odd while what follows changes.
    sequence: AtomicU32,
    /// The entry in use and the default, from 1 or 0 for none, the filled entries' bits, and the version.
    choices: UnsafeCell<[u8; 4]>,
    names: UnsafeCell<[EntryName; BANK_ENTRIES]>,
    _pad: [u8; 2],
    /// The name for a save. The interface writes it before the request.
    name: UnsafeCell<EntryName>,
}

const _: () = assert!(core::mem::offset_of!(Words, names) == 0x10 && core::mem::offset_of!(Words, name) == 0xc8);

// SAFETY: the task that owns each field is named above; the sequence tells a reader of a change.
unsafe impl Sync for Words {}

#[unsafe(link_section = ".bss.XM1_SETTINGS_BANK")]
static WORDS: Words = Words {
    request: AtomicU32::new(0),
    reply: AtomicU32::new(0),
    sequence: AtomicU32::new(0),
    choices: UnsafeCell::new([0; 4]),
    names: UnsafeCell::new([[0; NAME_BYTES]; BANK_ENTRIES]),
    _pad: [0; 2],
    name: UnsafeCell::new([0; NAME_BYTES]),
};

/// `None` also for a word that asks for nothing we know, which `refuse_unknown` clears.
pub fn request() -> Option<Request> {
    let word = WORDS.request.load(Relaxed);
    let entry = EntryIndex::new((word & 0xff) as usize)?;
    match word >> 8 {
        1 => Some(Request::Use(entry)),
        2 => {
            let name = unsafe { WORDS.name.get().read_volatile() };
            Some(Request::Save(entry, (name != [0; NAME_BYTES]).then_some(name)))
        }
        3 => Some(Request::Clear(entry)),
        4 => Some(Request::MakeDefault(entry)),
        5 => Some(Request::KeepOnCard),
        6 => Some(Request::Formatted),
        _ => None,
    }
}

pub fn refuse_unknown() {
    if WORDS.request.load(Relaxed) != 0 && request().is_none() {
        reply(Reply::NotNow);
    }
}

pub fn reply(reply: Reply) {
    WORDS.reply.store(reply as u32, Relaxed);
    fence(Release);
    WORDS.request.store(0, Relaxed);
}

pub fn show(bank: &Shown) {
    let sequence = WORDS.sequence.load(Relaxed);
    WORDS.sequence.store(sequence.wrapping_add(1), Relaxed);
    fence(Release);
    let number = |entry: Option<EntryIndex>| entry.map_or(0, |entry| entry.index() as u8 + 1);
    let filled = bank.names.iter().enumerate().fold(0, |bits, (index, name)| bits | u8::from(name.is_some()) << index);
    unsafe {
        WORDS.names.get().write_volatile(bank.names.map(|name| name.unwrap_or([0; NAME_BYTES])));
        WORDS.choices.get().write_volatile([number(bank.current), number(bank.default), filled, VERSION]);
    }
    fence(Release);
    WORDS.sequence.store(sequence.wrapping_add(2), Relaxed);
}
