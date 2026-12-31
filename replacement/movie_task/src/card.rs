//! The trial's card: stock's file service. It has no write in place but the whole header at the end, and the file has its
//! name when stock closes it, so a power cut loses the clip.
use core::mem::MaybeUninit;
use core::ptr::addr_of_mut;

use xm1_movie::file::HEADER_BYTES;
use xm1_movie::task::CardWork;

use crate::messages::{post, Code};
use crate::stock::*;

pub enum Step { Busy, Done, Failed }

#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    Nothing,
    /// The file is there and gets its beginning.
    WriteBeginning(u32),
    /// The place is the front, and the header follows.
    WriteHeader(u32),
}

#[link_section = ".data.state"]
static mut FILE: u32 = 0;
#[link_section = ".data.state"]
static mut NEXT: Next = Next::Nothing;
static EXTENSION: &[u8; 5] = b".MOV\0";
/// Stock's speeds of the memory clock for its writer.
const WRITER: u32 = 1;
const WRITES: u32 = 8;
const RESTS: u32 = 10;

extern "C" fn created(error: i32, file: u32) {
    unsafe { addr_of_mut!(FILE).write(file) };
    done(error, file);
}
extern "C" fn done(error: i32, _: u32) { post(Code::Card, error as u32) }

fn file() -> u32 { unsafe { addr_of_mut!(FILE).read() } }
fn then(next: Next) { unsafe { addr_of_mut!(NEXT).write(next) } }

fn append(from: u32, bytes: u32) {
    unsafe {
        xm1_stock_writer_clock(WRITER, WRITES);
        xm1_stock_file_write(done, file(), bytes, from);
    }
}

pub fn begin(work: CardWork) {
    then(Next::Nothing);
    match work {
        CardWork::Begin(header) => {
            then(Next::WriteBeginning(header.as_ptr() as u32));
            let mut name = MaybeUninit::<[u8; 188]>::zeroed();
            unsafe {
                if xm1_stock_clip_name(name.as_mut_ptr(), 0, 0) != 0 { return done(-1, 0); }
                xm1_stock_append_text(name.as_mut_ptr(), EXTENSION.as_ptr());
                xm1_stock_file_create(created, name.as_ptr(), 3);
            }
        }
        CardWork::Append { from, bytes } => append(from.0, bytes),
        CardWork::Header(header) => {
            then(Next::WriteHeader(header.as_ptr() as u32));
            unsafe { xm1_stock_file_seek(done, file(), 0, 0, 0) };
        }
        CardWork::Close => unsafe { xm1_stock_file_close(done, file(), 0, 0) },
        CardWork::Drop => unsafe { xm1_stock_file_drop(done, file()) },
        // The trial asks for no index, and the whole header is written at once.
        CardWork::AppendIndex(_) | CardWork::Commit | CardWork::LengthSector(_) | CardWork::FirstSector(_) | CardWork::LastLength(_) => done(0, 0),
    }
}

/// After an answer of the file service with this error.
pub fn go_on(error: u32) -> Step {
    unsafe { xm1_stock_writer_clock(WRITER, RESTS) };
    if error != 0 { return Step::Failed; }
    match unsafe { addr_of_mut!(NEXT).replace(Next::Nothing) } {
        Next::Nothing => Step::Done,
        Next::WriteBeginning(from) | Next::WriteHeader(from) => {
            append(from, HEADER_BYTES as u32);
            Step::Busy
        }
    }
}
