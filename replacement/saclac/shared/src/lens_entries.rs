//! Whether a lens is attached, and the stock entries that post to a lens task.

use crate::stock::Machine;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LensPresence { Absent, Present, Unknown }

pub trait LensPresenceSource {
    /// One sample, taken when a lens-reaching post is admitted. Absent requires an established
    /// no-lens observation; anything else returns Present or Unknown. The post happens after
    /// the sample, so no source can hold the answer through it: for C1 that holds only by the
    /// run condition (no lens mounted, body cap on).
    fn presence(&self) -> LensPresence;
}

/// Stock's S1-gate lens words, `0x00944580 + 0xbf54` and `+ 0xbf88` (literal `0x00d2529c`, test
/// at `0x00d25158..0x00d2517c`). The stock application images write them only through
/// `0x00634b1c` and `0x00634ed8`, with 0 or 1; the gate treats either word nonzero as a lens.
/// Read, never written.
pub const LENS_WORDS: [u32; 2] = [0x0095_04d4, 0x0095_0508];

/// Lens presence from [`LENS_WORDS`] through the machine's reads: Absent only when both read 0,
/// Present when both hold a value stock writes and one is 1, otherwise Unknown. Zero-sized over
/// `Guest`.
#[derive(Clone, Copy, Debug)]
pub struct StockLensWords<M>(pub M);

impl<M: Machine> LensPresenceSource for StockLensWords<M> {
    fn presence(&self) -> LensPresence { s1_gate(&self.0) }
}

fn s1_gate(machine: &impl Machine) -> LensPresence {
    match LENS_WORDS.map(|address| machine.read_u32(address)) {
        [0, 0] => LensPresence::Absent,
        [0 | 1, 0 | 1] => LensPresence::Present,
        _ => LensPresence::Unknown,
    }
}

/// The UI's lens-detect flag: bit `0x38` of stock's flag bitmap at `0x00944580 + 4 * 0x2cce`,
/// set by notification `0x38` and cleared by `0xb8` (`0x006329c4`/`0x00632a00`, bit index from
/// the range table at `0x007748dc`).
pub const LENS_DETECT_FLAG: (u32, u32) = (0x0094_f8bc, 1 << 24);

/// The lens driver's attach word, `0x0095e1d0 + 4`. In the application images only the retained
/// lens driver stores it (`0x006c1f00`, `0x006c2460`, `0x006c2868`, `0x006c28c0`, `0x006c2968`,
/// `0x006c6288`, `0x006c629c`), with 0 or 1.
pub const LENS_ATTACHED_WORD: u32 = 0x0095_e1d4;

/// [`StockLensWords`] that also requires stock's own detect state: Absent only when both S1-gate
/// words, the detect flag and the attach word all read 0; Present when every word holds a value
/// stock writes and any of them says attached; otherwise Unknown. Closes the windows where the
/// two words read 0 with a lens detected (each `0x38` message, `+0xbf5c`/`+0xbf7c` set).
#[derive(Clone, Copy, Debug)]
pub struct StockLensDetect<M>(pub M);

impl<M: Machine> LensPresenceSource for StockLensDetect<M> {
    fn presence(&self) -> LensPresence { detect_state(&self.0) }
}

fn detect_state(machine: &impl Machine) -> LensPresence {
    let words = s1_gate(machine);
    let flag = machine.read_u32(LENS_DETECT_FLAG.0) & LENS_DETECT_FLAG.1 != 0;
    match (words, flag, machine.read_u32(LENS_ATTACHED_WORD)) {
        (LensPresence::Absent, false, 0) => LensPresence::Absent,
        (LensPresence::Unknown, _, _) | (_, _, 2..) => LensPresence::Unknown,
        _ => LensPresence::Present,
    }
}

/// The source the C1 bank builds: the two S1-gate words until body evidence admits the detect
/// state (`--cfg xm1_c1_lens_detect`), as brief §3.8 requires.
#[cfg(not(xm1_c1_lens_detect))]
pub type C1LensSource<M> = StockLensWords<M>;
#[cfg(xm1_c1_lens_detect)]
pub type C1LensSource<M> = StockLensDetect<M>;

/// One sample of [`C1LensSource`]'s words.
pub fn lens_presence(machine: &impl Machine) -> LensPresence {
    if cfg!(xm1_c1_lens_detect) { detect_state(machine) } else { s1_gate(machine) }
}

/// The stock entries Root calls that post to lensdc (0x42xx) or lenscom (0x72xx).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum LensEntry {
    /// 0x4200.
    Start,
    /// 0x4201.
    Stop,
    /// 0x4214.
    ReportStatus,
    /// 0x4220.
    SelectDrive,
    /// 0x7210.
    SynchronizeAdjustment,
    /// 0x722d.
    Request,
    /// 0x7229, then 0x7213 until the lens answers.
    ReadAngularRate,
    /// 0x722a.
    RequestAngularRate,
}

/// Indexed by [`LensEntry`].
pub const LENS_ENTRIES: [u32; 8] =
    [0x76_d8f8, 0x76_d950, 0x76_f5dc, 0x76_f394, 0x74_4c48, 0x74_2a6c, 0x6b_7830, 0x6b_7840];

impl LensEntry {
    pub const fn address(self) -> u32 { LENS_ENTRIES[self as usize] }
}
