//! The file, through stock's file service. With stock's writer below it the file gets its name at the close, so a power cut
//! loses the clip.
use core::mem::MaybeUninit;
use core::ptr::addr_of_mut;

use xm1_movie::file::{LENGTH_SECTOR, SECTOR};
use xm1_movie::task::{CardOutcome, CardWork};

use crate::messages::{post, Code};
use crate::stock::*;

pub enum Step { Busy, Ended(CardOutcome) }

const NO_FILE: u32 = 0;

#[derive(Clone, Copy)]
struct Write { from: u32, bytes: u32 }

#[link_section = ".data.state"]
static mut FILE: u32 = NO_FILE;
/// Follows the answer of the create or the seek.
#[link_section = ".data.state"]
static mut NEXT: Option<Write> = None;
static EXTENSION: &[u8; 5] = b".MOV\0";
/// Stock's speeds of the memory clock for its writer.
const WRITER: u32 = 1;
const WRITES: u32 = 8;
const RESTS: u32 = 10;
/// The third argument of the seek.
const FROM_START: u32 = 0;
/// Gives the file its name and length. Only our own writer below the service has it.
const COMMIT: u32 = 2;

extern "C" fn created(error: i32, file: u32) {
    unsafe { addr_of_mut!(FILE).write(file) };
    done(error, file);
}
extern "C" fn done(error: i32, _: u32) { post(Code::Card, error as u32) }

fn file() -> u32 { unsafe { addr_of_mut!(FILE).read() } }
fn then(next: Write) { unsafe { addr_of_mut!(NEXT).write(Some(next)) } }

fn write_now(Write { from, bytes }: Write) {
    unsafe {
        // The service reads memory past the cache.
        xm1_stock_clean_cache(0, 0);
        xm1_stock_writer_clock(WRITER, WRITES);
        xm1_stock_file_write(done, file(), bytes, from);
    }
}

fn write_at(place: usize, bytes: &[u8]) {
    then(Write { from: bytes.as_ptr() as u32, bytes: bytes.len() as u32 });
    unsafe { xm1_stock_file_seek(done, file(), place as u32, 0, FROM_START) };
}

pub fn forget_file() { unsafe { addr_of_mut!(FILE).write(NO_FILE) } }

pub fn begin(work: CardWork) {
    match work {
        CardWork::Begin(header) => {
            let mut name = MaybeUninit::<[u8; 188]>::zeroed();
            unsafe {
                if xm1_stock_clip_name(name.as_mut_ptr(), 0, 0) != 0 { return done(-1, 0); }
                xm1_stock_append_text(name.as_mut_ptr(), EXTENSION.as_ptr());
                then(Write { from: header.as_ptr() as u32, bytes: header.len() as u32 });
                xm1_stock_file_create(created, name.as_ptr(), 3);
            }
        }
        CardWork::Append { from, bytes } => write_now(Write { from: from.0, bytes }),
        CardWork::AppendIndex(index) => write_now(Write { from: index.as_ptr() as u32, bytes: index.len() as u32 }),
        CardWork::Commit => unsafe { xm1_stock_file_seek(done, file(), 0, 0, COMMIT) },
        CardWork::Header(header) => write_at(SECTOR, &header[SECTOR..LENGTH_SECTOR]),
        CardWork::FirstSector(header) => write_at(0, &header[..SECTOR]),
        CardWork::LengthSector(sector) => write_at(LENGTH_SECTOR, sector),
        CardWork::Close | CardWork::Drop if file() == NO_FILE => done(0, 0),
        CardWork::Close => unsafe { xm1_stock_file_close(done, file(), 0, 0) },
        CardWork::Drop => unsafe { xm1_stock_file_drop(done, file()) },
    }
}

/// After an answer of the file service with this error.
pub fn go_on(error: u32) -> Step {
    const OUT: u32 = 1;
    const FULL: u32 = 3;
    unsafe { xm1_stock_writer_clock(WRITER, RESTS) };
    let next = unsafe { addr_of_mut!(NEXT).replace(None) };
    match (error, next) {
        (0, Some(write)) => {
            write_now(write);
            Step::Busy
        }
        (0, None) => Step::Ended(CardOutcome::Done),
        (OUT, _) => Step::Ended(CardOutcome::Out),
        (FULL, _) => Step::Ended(CardOutcome::Full),
        _ => Step::Ended(CardOutcome::Failed),
    }
}
