//! Whether a lens is attached, and the stock entries that post to a lens task.

use crate::stock::Machine;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LensPresence { Absent, Present, Unknown }

/// Stock's S1-gate lens words, `0x00944580 + 0xbf54` and `+ 0xbf88` (literal `0x00d2529c`, test
/// at `0x00d25158..0x00d2517c`). The stock application images write them only through
/// `0x00634b1c` and `0x00634ed8`, with 0 or 1; the gate treats either word nonzero as a lens.
/// Read, never written.
pub const LENS_WORDS: [u32; 2] = [0x0095_04d4, 0x0095_0508];

/// Absent only when both [`LENS_WORDS`] read 0, Present when both hold a value stock writes and one is 1.
#[inline(always)]
pub fn s1_gate(machine: &impl Machine) -> LensPresence {
    match LENS_WORDS.map(|address| machine.read_u32(address)) {
        [0, 0] => LensPresence::Absent,
        [0 | 1, 0 | 1] => LensPresence::Present,
        _ => LensPresence::Unknown,
    }
}

/// What Root sends towards an attached lens.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttachedLens {
    Refused,
    /// What stock's Root sends from the start to the switch-off in AF-S while no photo is taken.
    WithoutPhoto,
}

/// `WithoutPhoto` needs an image whose lens tasks clamp and time every drive; the stage refuses any other
/// (`XM1_LENS_BY_LAYER`).
pub const ATTACHED_LENS: AttachedLens = AttachedLens::WithoutPhoto;

impl AttachedLens {
    pub const fn admits(self, presence: LensPresence, without_photo: bool) -> bool {
        match presence {
            LensPresence::Absent => true,
            LensPresence::Present => matches!(self, Self::WithoutPhoto) && without_photo,
            LensPresence::Unknown => false,
        }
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
    /// Whether stock's Root enters it in AF-S with a lens while no photo is taken.
    pub const fn without_photo(self) -> bool { matches!(self, Self::Start | Self::Stop | Self::ReportStatus | Self::SelectDrive | Self::SynchronizeAdjustment | Self::Request) }

    /// Whether a Root with `policy` enters it now.
    #[inline(always)]
    pub fn admitted(self, policy: AttachedLens, machine: &impl Machine) -> bool { policy.admits(s1_gate(machine), self.without_photo()) }

    pub const fn address(self) -> u32 { LENS_ENTRIES[self as usize] }
}
