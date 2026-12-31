//! From the full press to the raw frame's end mark: machine 20's states 0, 2 and 3.
use xm1_picture_sequence::Mode;

use crate::record::{Ask, Notice, RequestId, Return, Setting, State, Word, SCENE_RECOGNITION};
use crate::{permission, stock, Outcome};

const FULL_PRESS: u16 = 0x206;
const WAITS_FOR_HALF_PRESS: u32 = 0x40;

/// What the dispatcher gets for a press that is not taken before the picture under way has ended.
const NOT_YET: Outcome = 0x83;

/// Event 1, state 0.
pub fn requested() -> Outcome {
    if stock::mode_of_next_picture() == Mode::LeftOut {
        stock::refuse_press();
        return 0;
    }
    begin(Before::Nothing)
}

/// Event 1, state 11: the files of the picture before are still open.
pub fn requested_while_saving() -> Outcome {
    let event = (Word::OwnEventCame.get() == 1).then(|| RequestId(Word::EventNumber.get()));
    if !may_follow() { return NOT_YET; }
    begin(Before::Open { event })
}

/// Event 1, states 12 and 15: the picture before waits only for machine 3 or the free space, and ends with the press.
pub fn requested_before_the_end() -> Outcome {
    if !may_follow() { return NOT_YET; }
    stock::notify_end(stock::oldest_press());
    stock::forget_request(stock::oldest_press());
    begin(Before::Ended)
}

fn may_follow() -> bool {
    let may = Word::Shown.get() == 1 && stock::mode_of_next_picture() == Mode::Followed;
    if !may { stock::refuse_press(); }
    may
}

#[derive(Clone, Copy)]
enum Before {
    Nothing,
    /// With the number of the frame module's event for its development, if that has come.
    Open { event: Option<RequestId> },
    Ended,
}

fn begin(before: Before) -> Outcome {
    if stock::message_code() == FULL_PRESS { stock::store_request(); }
    stock::reset_permission();
    if matches!(before, Before::Nothing) {
        stock::clear_development();
        stock::clear_pictures();
    }
    stock::clear_events();
    Word::Word4cbc.set(0);
    stock::set_byte_4e64();
    stock::dd78b8(Word::StoredFlags.get());
    stock::set_word_3d6c(0);
    stock::notify(Notice::Taken, stock::single_press());
    stock::notify_record_changed();
    stock::ask(Ask::Step6(stock::single_press()));
    stock::ask_df6a24();
    stock::set_word_4e88(stock::single_press());
    stock::copy_picture_settings();
    if Mode::of_next_picture(Word::Mode.get(), false) == Mode::LeftOut {
        stock::report_unfollowed_mode();
        return 0;
    }
    stock::dcd314();
    let event = if let Before::Open { event } = before { event } else { None };
    Word::EventCarried.set(event.is_some() as u32);
    Word::CarriedNumber.set(event.map_or(0, |event| event.0));
    stock::tell_machine_53([
        1,
        Word::ViewAfter.get(),
        Word::Word4ce0.get(),
        Word::Word4ce4.get(),
        Word::Word4d24.get(),
        Word::Mode.get(),
        Word::Word4d3c.get(),
        Word::Word4e54.get(),
        Word::Word4e84.get(),
        Word::Word4e94.get(),
    ]);
    Word::Word35ec.set(Word::Word35ec.get() | 4);
    if Word::StoredFlags.get() & WAITS_FOR_HALF_PRESS != 0 && !stock::half_press_is_ready() {
        stock::enter(State::HalfPress);
        return 0;
    }
    stock::enter(State::Exposing);
    if Word::Word3d60.get() != 1 {
        Word::CountedAtRequest.set(1);
        stock::count_picture(stock::single_press());
    }
    stock::dcccc4();
    stock::start_picture();
    stock::ask_return(Return::BeginPicture);
    stock::ask(Ask::Step20(stock::single_press()));
    match before {
        Before::Nothing => { stock::ask(Ask::Step5(stock::single_press())); }
        Before::Open { .. } => if Word::EventCarried.get() == 1 { stock::permit_development(RequestId(Word::CarriedNumber.get())); },
        Before::Ended => {}
    }
    Word::Accepted.set(0);
    0
}

pub fn accepted() -> Outcome {
    Word::Accepted.set(1);
    0
}

pub fn exposure_began() -> Outcome {
    stock::notify(Notice::ExposureBegan, stock::single_press());
    0
}

/// Event `0x23`, state 2.
pub fn while_exposing() -> Outcome {
    stock::ask(Ask::IsAtRest);
    let free = stock::machine_53_is_free();
    if Word::Word3ed4.get() != 1 || !free || !stock::live_view_is_due() || stock::ask_return(Return::IsPossible) != 1 { return 0; }
    if Setting::Mode.get() == SCENE_RECOGNITION && Word::Byte96a0.get() as u8 == 1 { return 0; }
    stock::enter(State::State13);
    if stock::review_flag() == 1 { stock::start_machine_0(); }
    return_to_live_view(if Word::Word4ca4.get() == 1 { Return::Step43 } else { Return::Step44 });
    0
}

/// Event `0x12`, state 2. The table leads to state 3.
pub fn raw_frame() -> Outcome {
    let number = RequestId(Word::RawFrameNumber.get());
    if stock::review_flag() == 1 { stock::start_machine_0(); }
    stock::ask(Ask::Step5(number));
    if Word::CountedAtRequest.get() != 1 { stock::count_picture(stock::single_press()); }
    stock::dccbb0();
    stock::store_press_with_one();
    stock::dcbafc(Word::PressWithOne.get());
    stock::notify_record_changed();
    stock::machine_53_is_free();
    if Word::Word3ed4.get() == 1 && stock::dd93a4() == 1 { stock::dd8728(); }
    stock::notify(Notice::RawFrame, stock::single_press());
    Word::Word3e98.set(1);
    Word::Word4cc8.set(1);
    stock::choose_permit_mode();
    if Word::PermitMode.get() != 0 {
        permission::open(stock::single_press);
    } else if Word::OwnEventCame.get() == 1 {
        let picture = || RequestId(Word::EventNumber.get());
        if permission::machine_3_permits(picture) { permission::open(picture); }
    } else if stock::ask(Ask::IsAtRest) == 1 {
        stock::dea0f0();
    }
    if Word::PermitOpen.get() == 1 { permission::give(RequestId(Word::PermitNumber.get())); }
    0
}

/// Event `0x16`, state 3.
pub fn raw_ended() -> Outcome {
    let free = stock::machine_53_is_free();
    Word::RawEnded.set(1);
    if !free { return 0; }
    if stock::live_view_follows() {
        if !stock::live_view_is_due() { return 0; }
        begin_live_view();
        return 0;
    }
    stock::enter(State::ShownWithoutLiveView);
    stock::notify(Notice::Shown, stock::single_press());
    if Word::Word3ed4.get() == 1 { stock::notify(Notice::Notice843, stock::single_press()); }
    Word::Word4cd4.set(1);
    0x80
}

pub fn begin_live_view() {
    stock::enter(State::LiveViewAndFiles);
    stock::ask_machine_48();
    return_to_live_view(Return::Step43);
}

fn return_to_live_view(step: Return) {
    if stock::is_in_first_four(Word::Word4ca0.get()) { stock::set_view_key(); }
    stock::ask_return(step);
}
