//! The bank at C in the state of the unit that keeps the settings (`replacement/settings_unit`).

use core::ptr::{read_volatile, write_volatile};
use ui_drawing::Short;
use ui_screens::{Bank, BankAction, BankSlot};

use crate::application::count_refusal;
use crate::message::post_to_application;
use crate::shared::Shared;

/// `verb << 8 | entry`. 0 is free, and the unit frees it.
const REQUEST: *mut u32 = 0x012f_8004 as *mut u32;
/// Odd while the unit writes what follows.
const SEQUENCE: *const u32 = 0x012f_800c as *const u32;
const STATE: *const State = 0x012f_8010 as *const State;
/// The name for a save. All zero keeps the entry's own.
const NEW_NAME: *mut [u8; NAME_BYTES] = 0x012f_80cc as *mut _;
const NAME_BYTES: usize = 26;
/// Wakes the unit in the application task.
const ASKED: u32 = 0x5354;

#[repr(C)]
#[derive(Clone, Copy)]
struct State {
    /// From 1. 0 is none.
    current: u8,
    default: u8,
    filled: u8,
    version: u8,
    names: [[u8; NAME_BYTES]; Bank::CAPACITY],
}

/// `Busy` while the unit writes, `Absent` in an image without it and until it has read the card.
pub fn read() -> Shared<Bank> {
    const VERSION: u8 = 1;
    // SAFETY: the unit's state is plain memory in every image.
    let (before, state, after) = unsafe { (read_volatile(SEQUENCE), read_volatile(STATE), read_volatile(SEQUENCE)) };
    if state.version != VERSION {
        return Shared::Absent;
    }
    if before != after || before % 2 != 0 {
        return Shared::Busy;
    }
    let slot = |number: u8| number.checked_sub(1).and_then(BankSlot::new);
    let name = |index: usize| {
        let bytes = &state.names[index];
        let length = bytes.iter().position(|byte| *byte == 0).unwrap_or(NAME_BYTES);
        (state.filled >> index & 1 != 0).then(|| Short::default().text(core::str::from_utf8(&bytes[..length]).unwrap_or("")))
    };
    Shared::Read(Bank::new(core::array::from_fn(name), slot(state.current), slot(state.default)))
}

#[derive(Clone, Copy)]
pub enum Verb {
    Use = 1,
    Save = 2,
    Clear = 3,
    MakeDefault = 4,
}

impl From<BankAction> for Verb {
    fn from(action: BankAction) -> Self {
        match action {
            BankAction::Save => Self::Save,
            BankAction::MakeDefault => Self::MakeDefault,
            BankAction::Clear => Self::Clear,
        }
    }
}

/// In the application task, as the unit itself.
pub fn ask(verb: Verb, slot: BankSlot) {
    // SAFETY: both words belong to the unit's callers while the request is free, and this task alone asks.
    unsafe {
        if matches!(read(), Shared::Absent) || read_volatile(REQUEST) != 0 {
            return count_refusal();
        }
        write_volatile(NEW_NAME, [0; NAME_BYTES]);
        write_volatile(REQUEST, (verb as u32) << 8 | u32::from(slot.index()));
    }
    post_to_application(ASKED);
}
