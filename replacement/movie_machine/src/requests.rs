//! What the recording's control asks: to begin a clip and to end it.
use crate::memory::{Byte, Word};
use crate::stock;

const BEGIN: u16 = 0x1336;
const END: u16 = 0x1342;
const END_FROM_INSIDE: u16 = 0x1344;

/// `limit` is in seconds.
#[no_mangle]
extern "C" fn xm1_movie_begin(request: u32, answer: u32, file: u32, limit: u32) {
    Word::Request.set(request);
    Word::Word31d68.set(0);
    Byte::Byte1f44.set(0);
    Byte::Byte1f45.set(0);
    stock::ask_recording(BEGIN, &[answer, file, limit], 12);
}

#[no_mangle]
extern "C" fn xm1_movie_end(reason: u8) { stock::ask_recording(END, &[reason.into(), 0, 0], 1) }

#[no_mangle]
extern "C" fn xm1_movie_end_from_inside() { stock::ask_recording(END_FROM_INSIDE, &[0; 3], 0) }
