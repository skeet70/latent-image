//! The clip's beginning: buffers, rates and the writer's request.
use crate::frames::end_of_second;
use crate::memory::{set_lost, write, write_half, Byte, Kind, Setting, Word, RECORD};
use crate::pictures::{Picture, Use, NONE};
use crate::{ending, stock, Outcome, GOES_ON};

const OPEN_REQUEST: u32 = RECORD + 0x19844;
const SOUND_RATE: u32 = 48_048;
const CHANNELS: u32 = 2;
const MARKS_FOR_A_CLIP: u32 = 232;

/// The picture buffers' place, the first word of what the writer is given after the formats.
struct Memory { layout: u32, pictures: u32, writer: [u32; 12] }
/// Stream banks, two small stores, ring, header.
const LARGE: Memory = Memory {
    layout: 0,
    pictures: 5,
    writer: [0x4693_d200, 1 << 20, 0x46a3_d200, 1 << 20, 0x4733_7200, 0x1857_a8e0, 0x1f8b_dfc0, 1 << 20, 0x4733_5200, 0x1000, 0x4733_6200, 0x1000],
};
const SMALL: Memory = Memory {
    layout: 1,
    pictures: 34,
    writer: [0x4bc0_4080, 0x8_0000, 0x4bc8_4080, 0x8_0000, 0x4be3_2080, 0x13a7_fa60, 0x5f8b_dfc0, 1 << 20, 0x4be3_0080, 0x1000, 0x4be3_1080, 0x1000],
};

/// Event: the request has come.
pub fn requested() -> Outcome {
    set_lost(0);
    stock::prepare_writer();
    let (work, settings) = stock::open_work();
    stock::clear_picture_settings(settings);
    settings.set(Setting::Selected, stock::selected_view());
    stock::use_view(settings.get(Setting::Selected));
    write_half(settings.0 + 0x1680, 0);
    write_half(settings.0 + 0x1682, 1);
    stock::keep_message(work.message_place());
    write(work.settings_place(), settings.0);
    stock::clear_marks(work, MARKS_FOR_A_CLIP);
    work.clear_times();
    write(work.request_place(), Word::Request.get());
    stock::prepare_view();
    stock::watch_work(work);
    Word::Word1e1c.set(0);
    for byte in [Byte::Byte81d0, Byte::FirstPictureKept, Byte::SecondNoticed, Byte::Byte18e65] { byte.set(0); }
    Word::Word196f0.set(0);

    let Some(kind) = Kind::of(settings) else {
        stock::stop();
        return GOES_ON;
    };
    let rate = if kind != Kind::Vga && settings.get(Setting::Rate) == 1 { 60 } else { 30 };
    let memory = if kind == Kind::Vga { &SMALL } else { &LARGE };
    Word::Layout.set(memory.layout);
    Word::SensorRate.set(rate);
    Word::FileRate.set(rate);
    Word::ThumbnailWork.set(0x5f8b_1ae0);
    Word::Thumbnail.set(0x5f8b_b0e0);
    Word::PictureCount.set(memory.pictures);
    for index in 0..memory.pictures { Picture(index).clear(); }
    Word::ReferenceCount.set(2);
    for index in 0..2 { write(RECORD + Word::References as u32 + 4 * index, Use::Unused as u32); }
    for word in [Word::FirstCopyNumber, Word::SecondCopyNumber, Word::Turn, Word::Arrived, Word::Coding, Word::Word81e4, Word::Word81f4] { word.set(0); }
    Word::LatestPicture.set(NONE);
    ending::clear_tags();
    write_half(settings.0 + 0x1774, rate as u16);
    write_half(settings.0 + 0x1776, rate as u16);
    stock::begin_view(work);
    Word::NextPicture.set(1);
    Word::LastPicture.set(end_of_second(work.seconds().wrapping_mul(rate), rate));

    let size = match kind {
        Kind::Vga => 0,
        Kind::Hd => 2,
        Kind::Full => 3,
    };
    let formats = [0, size, rate, SOUND_RATE, CHANNELS];
    for (index, value) in formats.iter().chain(&memory.writer).enumerate() { write(OPEN_REQUEST + 4 * index as u32, *value); }
    stock::set_answer(OPEN_REQUEST + 4 * 17, stock::Answer::Opened);
    stock::writer_open(OPEN_REQUEST);
    GOES_ON
}

/// Event: the view gives pictures.
pub fn view_runs() -> Outcome {
    Byte::Byte18e65.set(1);
    stock::ask_view();
    stock::ask_exposure();
    GOES_ON
}

pub fn view_runs_at_the_end() -> Outcome {
    Byte::Byte18e65.set(1);
    stock::request_empty();
    GOES_ON
}

pub fn view_is_asked_to_end() -> Outcome {
    Byte::Byte18e64.set(1);
    if Byte::Byte18e65.get() == 1 { stock::request_empty(); }
    if Word::Coding.get() != 1 { ending::request_the_rest(); }
    GOES_ON
}
