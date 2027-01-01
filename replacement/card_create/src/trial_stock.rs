//! An emulator trial. After each picture of ours another file is written through the same entries that the file service
//! calls: one by stock, or with the clip calls one of ours.

use super::*;
use crate::filesystem_catalog::CLIPS;

#[link_section = ".state.trial"]
static mut PATH: OpenPath = *b"A:\\DCIM\\963_FUJI\\DSCF0100.MOV\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";
const LAST_DIGIT: usize = 24;
/// Stock's letter for the volume on the card (`0x7021b0`).
const CARD_LETTER: u32 = 0x91_8848;
/// The first statuses that are not 0 of the open, of what follows and of the close, and the files written.
#[link_section = ".state.trial"]
#[export_name = "picture_trial"]
static mut SEEN: [u32; 4] = [0; 4];
/// Stock's code, which stays as it is.
const DATA: u32 = 0x61_c400;

enum Step {
    Write { from: u32, bytes: u32 },
    Place(u32),
    Commit,
}
use Step::*;

const STOCK: &[Step] = &[Write { from: DATA, bytes: 300_000 }];
/// The order of a recorded clip: header space, data, a sector in the header, commits, the header at the end.
const CLIP: &[Step] = &[
    Write { from: DATA, bytes: 4096 },
    Write { from: DATA, bytes: 300_001 },
    Place(3584),
    Write { from: DATA + 0x1_0000, bytes: 512 },
    Commit,
    Write { from: DATA, bytes: 70_000 },
    Write { from: DATA, bytes: 64 },
    Commit,
    Place(512),
    Write { from: DATA + 0x2_0000, bytes: 3072 },
    Place(0),
    Write { from: DATA + 0x3_0000, bytes: 512 },
];

/// The close of the trial's own clip comes back here.
#[link_section = ".state.trial"]
static mut INSIDE: u32 = 0;

#[inline(never)]
pub(super) fn after_a_picture() {
    // SAFETY: Task 28 after a close of ours, so the writer is free. The entries are called as the file service calls them.
    unsafe {
        if core::ptr::replace(addr_of_mut!(INSIDE), 1) == 0 {
            write_a_file();
            write_volatile(addr_of_mut!(INSIDE), 0);
        }
    }
}

/// # Safety
/// As for the caller.
unsafe fn write_a_file() {
    unsafe {
        let seen = &mut *addr_of_mut!(SEEN);
        let Some(index) = (1..=load(FILE_COUNT)).find(|index| load(file(*index)) == FREE) else { return };
        (*addr_of_mut!(PATH))[0] = byte(CARD_LETTER);
        (*addr_of_mut!(PATH))[LAST_DIGIT] += 1;
        seen[0] |= xm1_picture_open(addr_of!(PATH), b'w'.into(), index, 1);
        if seen[0] != 0 {
            return;
        }
        for step in if CLIPS { CLIP } else { STOCK } {
            let mut raw = 0;
            match *step {
                Write { from, bytes } => {
                    xm1_picture_write(index, from as *const u8, bytes, &mut raw);
                }
                Place(at) => raw = xm1_picture_seek(index, 0, at, 0, 0),
                Commit => raw = xm1_picture_seek(index, 2, 0, 0, 2),
            }
            seen[1] |= raw;
        }
        seen[2] |= xm1_picture_close(index);
        seen[3] += 1;
    }
}
