//! The player's state and its commands (`replacement/playback_task`).

use core::ptr::{read_volatile, addr_of};
use core::slice;
use ui_drawing::Samples;
use ui_control::PlayerCommand;
use ui_screens::{Erase, EraseQuestion, EraseReason, EraseStage, Exposed, Page, PageSize, PictureFile, PlayerDisplay, PlayerReason, Playing, Zoom};
use ui_session::player_words;

use crate::message::post_to_player;
use crate::shared::Shared;

const STATE: *const State = 0x012e_ff00 as *const State;

#[repr(C)]
#[derive(Clone, Copy)]
struct State {
    version: [u8; 4],
    /// Odd while the player writes.
    sequence: u32,
    last_command: u32,
    display: u32,
    reason: u32,
    count: u32,
    place: u32,
    folder: u16,
    number: u16,
    name: [u8; 12],
    kind: u8,
    unused: u8,
    zoom_level: u8,
    zoom_levels: u8,
    moves: [u8; 4],
    page_cells: u32,
    page_first: u32,
    failed: [u32; 4],
    exif: u32,
    exif_bytes: u32,
    details: u32,
}

/// Behind the state of a player that erases.
#[repr(C)]
#[derive(Clone, Copy)]
struct EraseState {
    stage: u32,
    reason: u32,
    wanted: u32,
    erased: u32,
    protected: u32,
    /// 1 when the picture is a RAW and a JPEG.
    pair: u32,
}

const _: () = assert!(size_of::<State>() == 0x58);

/// `Busy` while the player writes, `Absent` in an image without it.
pub fn read() -> Shared<Playing> {
    // SAFETY: the state's place is plain memory in every image.
    let state = unsafe { read_volatile(STATE) };
    let erases = match &state.version {
        b"PLY1" => false,
        b"PLY2" => true,
        _ => return Shared::Absent,
    };
    if state.sequence % 2 != 0 {
        return Shared::Busy;
    }
    // SAFETY: this player's state goes on with these words.
    let erase = erases.then(|| unsafe { read_volatile(STATE.add(1).cast::<EraseState>()) });
    let playing = playing(&state, erase);
    // SAFETY: as above.
    let after = unsafe { read_volatile(addr_of!((*STATE).sequence)) };
    if after == state.sequence { Shared::Read(playing) } else { Shared::Busy }
}

fn playing(state: &State, erase: Option<EraseState>) -> Playing {
    const JPEG: u8 = 1;
    const RAW: u8 = 4;
    Playing {
        display: display(state),
        file: PictureFile { folder: state.folder, number: state.number, jpeg: state.kind & JPEG != 0, raw: state.kind & RAW != 0 },
        place: state.place,
        count: state.count,
        zoom: Zoom { level: state.zoom_level, levels: state.zoom_levels, moves: state.moves },
        exposed: exposed(state),
        histogram: histogram(state.details),
        erase: erase.map(|erase| Erase { stage: stage(&erase), wanted: erase.wanted, erased: erase.erased, protected: erase.protected, pair: erase.pair == 1 }),
    }
}

fn display(state: &State) -> PlayerDisplay {
    let reason = match state.reason {
        1 => PlayerReason::NoCard,
        2 => PlayerReason::File,
        3 => PlayerReason::Damaged,
        4 => PlayerReason::TooLarge,
        5 => PlayerReason::Unsupported,
        6 => PlayerReason::NoAnswer,
        7 => PlayerReason::DeviceLost,
        _ => PlayerReason::Display,
    };
    match state.display {
        1 => PlayerDisplay::Loading,
        2 | 3 => PlayerDisplay::Photo,
        4 => PlayerDisplay::Page(Page {
            size: if state.page_cells == 100 { PageSize::Hundred } else { PageSize::Nine },
            first: state.page_first,
            failed: state.failed,
        }),
        5 => PlayerDisplay::CannotShow(reason),
        6 => PlayerDisplay::NoPictures,
        _ => PlayerDisplay::Nothing,
    }
}

fn stage(erase: &EraseState) -> EraseStage {
    let reason = match erase.reason {
        1 => EraseReason::Protected,
        2 => EraseReason::CardLocked,
        3 => EraseReason::BatteryLow,
        4 => EraseReason::Changed,
        5 => EraseReason::CardDamaged,
        6 => EraseReason::CardError,
        7 => EraseReason::NoCard,
        8 => EraseReason::Stopped,
        9 => EraseReason::NotInThisImage,
        10 => EraseReason::PictureBeingSaved,
        11 => EraseReason::NotNow,
        _ => EraseReason::Other,
    };
    match erase.stage {
        1 => EraseStage::Checking,
        2 if reason == EraseReason::CardDamaged => EraseStage::Asking(EraseQuestion::NameOnly),
        2 => EraseStage::Asking(EraseQuestion::Pictures),
        3 => EraseStage::Refused(reason),
        4 => EraseStage::Working,
        5 => EraseStage::Done,
        6 => EraseStage::Ended(reason),
        _ => EraseStage::None,
    }
}

fn exposed(state: &State) -> Exposed {
    /// An EXIF segment holds no more.
    const MOST: u32 = 0x1_0000;
    if state.exif == 0 || state.exif_bytes > MOST {
        return Exposed::default();
    }
    // SAFETY: the block stays in the player's file buffer until the sequence moves, which `read` checks afterwards.
    Exposed::read(unsafe { slice::from_raw_parts(state.exif as *const u8, state.exif_bytes as usize) })
}

/// The counts of the brightness lead the details.
fn histogram(details: u32) -> Option<Samples> {
    const LEVELS: usize = 256;
    const EACH: usize = LEVELS / Samples::COUNT;
    if details == 0 {
        return None;
    }
    let counts = details as *const u32;
    // SAFETY: the player keeps the 256 counts at this place.
    let count = |level: usize| unsafe { read_volatile(counts.add(level)) };
    let sums: [u32; Samples::COUNT] = core::array::from_fn(|index| (index * EACH..(index + 1) * EACH).fold(0, |sum: u32, level| sum.saturating_add(count(level))));
    let most = sums.iter().copied().max().unwrap_or(0).max(1);
    Some(Samples(sums.map(|sum| (u64::from(sum) * 255 / u64::from(most)) as u8)))
}

/// Numbers the commands, in the application task.
pub struct Teller {
    last: u32,
    question: u32,
}

impl Teller {
    pub const fn new() -> Self {
        Self { last: 0, question: 0 }
    }

    pub fn tell(&mut self, command: PlayerCommand) {
        let [verb, argument] = player_words(command);
        self.last = self.last.wrapping_add(1);
        let argument = match command {
            PlayerCommand::Erase(_) => {
                self.question = self.last;
                argument
            }
            PlayerCommand::EraseConfirmed => self.question,
            _ => argument,
        };
        post_to_player(&mut [self.last, verb, argument]);
    }
}
