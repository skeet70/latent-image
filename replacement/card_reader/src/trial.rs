//! The emulator trial: at stock's first open below `DCIM`, the reader reads the same file, then files from the cards that
//! `run-card-reader-trial.sh` puts behind the boot card's volume.

use crate::camera::Volume;
use crate::filesystem_format::SectorCount;
use crate::session::{Place, Refusal, Session};
use core::ptr::{addr_of_mut, read_volatile, write_volatile};

extern "C" {
    /// 0x701634 past the branch to [`xm1_card_reader_open`].
    fn card_reader_stock_open(path: *const u8, mode: u32, index: u32, word: u32) -> u32;
}

/// The first sector of the embedded card and its capacity.
const CARDS: [(u32, u32); 4] = [(9_000_000, 4_081), (9_100_000, 10_109), (9_200_000, 4_300_000), (14_000_000, 6_112)];
const PATHS: [&str; 6] = [
    "A:/CONTIG.BIN", "A:/FRAG.BIN", "A:/A long name with 41 letters in total.txt", "A:/VALID.BIN", "A:/DCIM/100_FUJI/DSCF0001.RAF", "A:/DELETED.BIN",
];
const ROWS: usize = 1 + CARDS.len() * PATHS.len();

/// `run-card-reader-trial.sh` reads these from the memory dump.
#[repr(C)]
#[derive(Clone, Copy)]
struct Row {
    /// Zero, or the refusal.
    refusal: u32,
    size: u32,
    read: u32,
    crc: u32,
}

#[repr(C)]
struct Receipt {
    magic: u32,
    rows: u32,
    row: [Row; ROWS],
}

const MAGIC: u32 = 0x3152_4443;
const BUFFER: usize = 4096;

#[repr(C, align(32))]
struct Buffer([u8; BUFFER]);

#[link_section = ".state.receipt"]
#[export_name = "card_reader_receipt"]
static mut RECEIPT: Receipt = Receipt { magic: 0, rows: 0, row: [Row { refusal: 0, size: 0, read: 0, crc: 0 }; ROWS] };
#[link_section = ".state.session"]
static mut SESSION: Session = Session::new();
#[link_section = ".state.buffer"]
static mut BYTES: Buffer = Buffer([0; BUFFER]);

fn crc32(state: u32, bytes: &[u8]) -> u32 {
    bytes.iter().fold(state, |state, &byte| (0..8).fold(state ^ u32::from(byte), |state, _| (state >> 1) ^ (0xedb8_8320 & (state & 1).wrapping_neg())))
}

fn read_whole(session: &mut Session, buffer: &mut [u8], place: Place, path: &str) -> Row {
    let mut row = Row { refusal: 0, size: 0, read: 0, crc: 0 };
    let mut state = u32::MAX;
    let mut step = |row: &mut Row| -> Result<(), Refusal> {
        row.size = session.open(place, path)?;
        while row.read < row.size {
            let count = session.read(buffer)?;
            state = crc32(state, &buffer[..count]);
            row.read += count as u32;
        }
        Ok(())
    };
    if let Err(refusal) = step(&mut row) {
        row.refusal = refusal as u32;
    }
    row.crc = !state;
    row
}

/// # Safety
/// Stock's callers: `path` holds 48 bytes, and Task 28 runs this.
#[no_mangle]
pub unsafe extern "C" fn xm1_card_reader_open(path: *const u8, mode: u32, index: u32, word: u32) -> u32 {
    // SAFETY: the statics belong to Task 28.
    unsafe {
        let bytes = &*path.cast::<[u8; 48]>();
        let receipt = addr_of_mut!(RECEIPT);
        if mode as u8 == b'r' && bytes[2..8].eq_ignore_ascii_case(b"\\DCIM\\") && read_volatile(addr_of_mut!((*receipt).magic)) == 0 {
            write_volatile(addr_of_mut!((*receipt).magic), MAGIC);
            let volume = Volume(u32::from(bytes[0].to_ascii_uppercase() - b'A'));
            let session = &mut *addr_of_mut!(SESSION);
            let buffer = &mut (*addr_of_mut!(BYTES)).0;
            let end = bytes.iter().position(|&byte| byte == 0).unwrap_or(bytes.len());
            let opened = core::str::from_utf8(&bytes[..end]).unwrap_or("");
            (*receipt).row[0] = read_whole(session, buffer, Place::whole(volume), opened);
            write_volatile(addr_of_mut!((*receipt).rows), 1);
            for (card, &(start, capacity)) in CARDS.iter().enumerate() {
                for (file, name) in PATHS.iter().enumerate() {
                    let place = Place { volume, start, capacity: SectorCount(capacity) };
                    let at = 1 + card * PATHS.len() + file;
                    (*receipt).row[at] = read_whole(session, buffer, place, name);
                    write_volatile(addr_of_mut!((*receipt).rows), at as u32 + 1);
                }
            }
        }
        card_reader_stock_open(path, mode, index, word)
    }
}
