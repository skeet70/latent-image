//! A picture's way: from the sensor into a buffer, to the engine, and its buffer back to the image path.
use core::num::NonZeroU32;

use crate::memory::{copy, enter, lost, set_lost, Byte, Kind, Setting, Stage, Word, RECORD};
use crate::pictures::{free, oldest, release_waiting, Field, Picture, Reference, State, Use, NONE};
use crate::{ending, stock, Outcome, GOES_ON};

const MOST_LOST: u32 = 10;
const SECOND_IS_THERE: u32 = 0x110;
/// The writer's request for a picture.
const CODE_REQUEST: u32 = RECORD + 0x1988c;
const START_REQUEST: u32 = RECORD + 0x196f4;
/// The exposure's values of the latest picture, and the two copies that a header's data is made from.
const LATEST_VALUES: [(u32, u32); 2] = [(RECORD + 0x198cc, 261), (RECORD + 0x19ce0, 10)];
const FIRST_COPY: [u32; 2] = [RECORD + 0x18e74, RECORD + 0x19288];
const SECOND_COPY: [u32; 2] = [RECORD + 0x192b4, RECORD + 0x196c8];

/// Event: the image path has filled a buffer.
pub fn arrived() -> Outcome {
    take_picture();
    if stock::is_first_picture() {
        start_writer();
    } else if can_code() {
        code();
    }
    GOES_ON
}

/// The picture comes too late: the clip ends.
pub fn arrived_at_the_end() -> Outcome {
    stock::release_buffer(stock::message().buffer);
    release_waiting();
    GOES_ON
}

/// Event: the writer has begun the file.
pub fn started() -> Outcome {
    release_first();
    if can_code() { code(); }
    GOES_ON
}

pub fn started_at_the_end() -> Outcome {
    release_first();
    ending::take_status();
    ending::stop_writer();
    GOES_ON
}

/// Event: the engine has coded a picture.
pub fn coded() -> Outcome {
    ending::take_status();
    picture_is_coded();
    if stock::was_last_picture() {
        enter(Stage::Ending);
        ending::stop_writer();
    } else if can_code() {
        code();
    }
    GOES_ON
}

pub fn coded_at_the_end() -> Outcome {
    ending::take_status();
    picture_is_coded();
    ending::request_the_rest();
    ending::when_empty();
    GOES_ON
}

/// The numbers go on from the message's.
pub fn numbered() -> Outcome {
    let number = stock::message().buffer;
    Word::Arrived.set(number.wrapping_sub(1));
    Word::NextPicture.set(number);
    ending::take_status();
    stock::ask_for_pictures();
    GOES_ON
}

fn take_picture() {
    stock::select_work();
    let settings = stock::settings();
    let message = stock::message();
    let picture = free();
    if !picture.exists() {
        stock::release_buffer(message.buffer);
        set_lost(lost() + 1);
        if lost() == MOST_LOST {
            Word::LastPicture.set(end_of_second(Word::NextPicture.get(), Word::FileRate.get()));
            stock::set_ending(2);
        }
        return;
    }
    let number = Word::Arrived.get();
    picture.enter(State::Waiting);
    picture.set(Field::Buffer, message.buffer);
    picture.set(Field::Number, number);
    picture.set(Field::Word0, 0);
    picture.set(Field::First, message.first);
    picture.set(Field::WordC, message.word_14);
    picture.set(Field::Width, message.width);
    picture.set(Field::Height, message.height);
    picture.set(Field::Bytes, message.width.wrapping_mul(message.height));
    picture.set(Field::Limit, 1 << 20);
    picture.set(Field::Turn, message.turn);

    let before = Picture(Word::LatestPicture.get());
    if before.exists() && settings.get(Setting::Repeats) == 1 && before.get(Field::State) == State::Kept as u32 && before.get(Field::Held) != 1 {
        before.set(Field::Held, 0);
        before.release();
    }
    Word::LatestPicture.set(picture.0);
    Word::LatestNumber.set(number);
    keep_values(number);
    if number == 0 {
        Word::FirstPicture.set(message.first);
        Word::Turn.set(message.turn);
    }
    Word::Arrived.set(number.wrapping_add(1));
}

/// The two copies take turns, so that one is whole.
fn keep_values(number: u32) {
    let follows = |copy: Word| number == copy.get().wrapping_add(1);
    let to = if !follows(Word::FirstCopyNumber) && follows(Word::SecondCopyNumber) {
        Word::FirstCopyNumber.set(number);
        FIRST_COPY
    } else {
        Word::SecondCopyNumber.set(number);
        SECOND_COPY
    };
    for (to, (from, words)) in to.into_iter().zip(LATEST_VALUES) { copy(to, from, words); }
}

pub fn end_of_second(picture: u32, rate: u32) -> u32 {
    match past_second(picture, rate) {
        0 => picture,
        past => picture.wrapping_add(rate).wrapping_sub(past),
    }
}

/// Setup gives both rates a value before the first picture.
fn past_second(picture: u32, rate: u32) -> u32 { NonZeroU32::new(rate).map_or(0, |rate| picture % rate) }

/// The writer makes the thumbnail of the first picture before it begins.
fn start_writer() {
    stock::select_work();
    let shape = match stock::settings().get(Setting::Rate) {
        0 | 3 => 1,
        1 => 0,
        2 => 2,
        _ => {
            stock::stop();
            2
        }
    };
    stock::writer_thumbnail(START_REQUEST, shape, Word::FirstPicture.get(), Word::ThumbnailWork.get(), Word::Thumbnail.get());
    stock::set_answer(START_REQUEST, stock::Answer::Started);
    Word::Coding.set(1);
    stock::writer_start(START_REQUEST);
}

fn can_code() -> bool { Word::Coding.get() != 1 && oldest(State::Waiting).exists() }

fn code() {
    let picture = oldest(State::Waiting);
    picture.enter(State::AtEngine);
    let latest = Reference::of(Use::Latest);
    if latest.exists() { latest.becomes(Use::LookedAt); }
    let written = Reference::of(Use::Unused);
    written.becomes(Use::Written);
    let number = Word::NextPicture.get();
    for (index, value) in [latest.address(), picture.get(Field::First), written.address(), number].into_iter().enumerate() {
        crate::memory::write(CODE_REQUEST + 4 * index as u32, value);
    }
    stock::set_answer(CODE_REQUEST + 16, stock::Answer::Coded);
    Word::NextPicture.set(number.wrapping_add(1));
    Word::Coding.set(1);
    stock::writer_code(CODE_REQUEST);
}

fn picture_is_coded() {
    let work = stock::select_work();
    let settings = stock::settings();
    Word::Coding.set(0);
    let picture = oldest(State::AtEngine);
    let number = picture.get(Field::Number);
    let mut keeps = number == 0 && Byte::FirstPictureKept.get() != 2;
    if settings.get(Setting::Repeats) == 1 {
        keeps |= picture.get(Field::Held) == 1 || number == Picture(Word::LatestPicture.get()).get(Field::Number);
    }
    if keeps { picture.enter(State::Kept) } else { picture.release() }

    let looked_at = Reference::of(Use::LookedAt);
    let written = Reference::of(Use::Written);
    if looked_at.exists() { looked_at.becomes(Use::Unused); }
    written.becomes(Use::Latest);

    if Kind::of(settings).is_none() {
        stock::stop();
        return;
    }
    let (next, rate) = (Word::NextPicture.get(), Word::SensorRate.get());
    let first_notice = next == rate.wrapping_add(2) && Byte::SecondNoticed.get() != 1;
    if !first_notice && (next == rate.wrapping_add(1) || past_second(next, rate) != 1) { return; }
    Byte::SecondNoticed.set(1);
    stock::notify(work, SECOND_IS_THERE);
}

/// The first picture was kept for the thumbnail.
fn release_first() {
    Byte::FirstPictureKept.set(2);
    Word::Coding.set(0);
    let picture = oldest(State::Kept);
    if picture.0 != NONE && picture.get(Field::Number) == 0 && picture.get(Field::Held) != 1 { picture.release(); }
    for (task, priority) in [(3, 4), (29, 4), (73, 9)] { stock::set_priority(task, priority); }
}
