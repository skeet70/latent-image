//! What the writer's answers say, and the clip's end.
use crate::memory::{enter, write, Byte, Setting, Settings, Stage, Word, RECORD};
use crate::pictures::release_waiting;
use crate::stock::{self, Answer};
use crate::{Outcome, ENDED, GOES_ON};

const CLIP_ENDS: u32 = 0x10e;
const STOP_REQUEST: u32 = RECORD + 0x198a0;
const CLOSE_REQUEST: u32 = RECORD + 0x198ac;
/// The camera's data for the header, and its parts.
const TAGS: u32 = 0x0158_3fe8;
const TAG_PARTS: [u32; 3] = [TAGS, TAGS + 0x1ac, TAGS + 0x4f0];
pub const TAGS_LAST: u32 = TAGS + 0xedec;
const PLACE: u32 = 0x0159_2dd4;

/// Bits of the writer's answers. Stock's writer sets 1 and 2 with its errors and 2 at the limit of the file or the card.
const FAULT: u32 = 1 << 1;
const LIMIT: u32 = 1 << 2;
const BIT_3: u32 = 1 << 3;

const MARK_ENDED: u32 = 160;
const MARK_CLOSED: u32 = 161;
const MARK_EMPTY: u32 = 162;
const MARK_LAST_VIEW: u32 = 163;

pub fn status_then_pictures() -> Outcome {
    take_status();
    stock::ask_for_pictures();
    GOES_ON
}

pub fn status_then_stop() -> Outcome {
    take_status();
    stop_writer();
    GOES_ON
}

/// Event: the writer has stopped, and takes the header's data.
pub fn stopped() -> Outcome {
    take_status();
    close_file();
    GOES_ON
}

/// Event: the file is closed.
pub fn closed() -> Outcome {
    mark(MARK_CLOSED);
    take_status();
    end()
}

/// Event: the task has been asked to end the clip from inside.
pub fn ended() -> Outcome {
    mark(MARK_ENDED);
    if Byte::Byte81d0.get() == 1 { stock::request_empty() } else { mark(MARK_EMPTY) }
    end()
}

pub fn view_has_stopped() -> Outcome {
    mark(MARK_EMPTY);
    end()
}

pub fn emptied() -> Outcome {
    mark(MARK_EMPTY);
    release_waiting();
    Byte::Byte81d0.set(0);
    when_empty();
    GOES_ON
}

pub fn last_view() -> Outcome {
    mark(MARK_LAST_VIEW);
    when_empty();
    GOES_ON
}

pub fn status_then_rest() -> Outcome {
    take_status();
    request_the_rest();
    GOES_ON
}

pub fn rest_then_empty() -> Outcome {
    request_the_rest();
    when_empty();
    GOES_ON
}

pub fn request_the_rest() { stock::request_rest() }

pub fn when_empty() {
    if stock::is_empty() {
        enter(Stage::Emptied);
        stock::buffers_are_done();
    }
}

fn mark(mark: u32) { stock::mark(stock::select_work(), mark) }

fn end() -> Outcome {
    if !stock::all_is_marked() { return GOES_ON; }
    enter(Stage::AtRest);
    if Word::File.get() == 0 {
        stock::end_other_work();
        stock::forget_work();
    } else {
        stock::stop_view();
        stock::forget_work();
        Word::File.set(0);
    }
    ENDED
}

pub fn take_status() {
    let (answer, status) = stock::writer_answer();
    let Some(answer) = answer else { return stock::stop() };
    stock::set_ending(match status {
        _ if status & (FAULT | BIT_3) != 0 => 2,
        _ => (status & 1) << 2,
    });
    if answer != Answer::Closed && status & BIT_3 != 0 { Word::Word81f4.set(1); }
    if !matches!(answer, Answer::Closed | Answer::Stopped) && status & LIMIT != 0 { stock::limit_was_reached(); }
}

fn word_81f4() -> u32 {
    match Word::Word81f4.get() {
        value @ (0 | 1) => value,
        _ => {
            stock::stop();
            0
        }
    }
}

/// The clip goes on to the end of its second.
pub fn stop_writer() {
    let work = stock::select_work();
    stock::stop_view();
    stock::notify(work, CLIP_ENDS);
    write(STOP_REQUEST + 4, word_81f4());
    write(STOP_REQUEST + 8, match Word::Turn.get() {
        turn @ 2..=4 => turn - 1,
        _ => 0,
    });
    stock::set_answer(STOP_REQUEST, Answer::Stopped);
    stock::writer_stop(STOP_REQUEST);
}

fn close_file() {
    stock::select_work();
    let settings: Settings = stock::settings();
    stock::set_priority(29, 7);
    settings.set(Setting::Word690, 0);
    stock::fill_tags(settings, TAG_PARTS, TAGS_LAST);
    for (index, part) in TAG_PARTS.into_iter().enumerate() { write(CLOSE_REQUEST + 4 * index as u32, part); }
    write(CLOSE_REQUEST + 12, if settings.get(Setting::WithPlace) == 0 { 0 } else { PLACE });
    write(CLOSE_REQUEST + 16, word_81f4());
    stock::set_answer(CLOSE_REQUEST + 20, Answer::Closed);
    stock::writer_close(CLOSE_REQUEST);
}

/// The empty tags, before the clip.
pub fn clear_tags() { stock::clear_tags(TAG_PARTS, TAGS_LAST) }
