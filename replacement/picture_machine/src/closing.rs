//! From live view's return to the picture's end: machine 20's states 10, 11, 12 and 15. The development's events come in
//! state 10 or, when live view is back before the file is closed, in state 11.
use crate::record::{Ask, Mark, Notice, RequestId, Return, Setting, State, Word, LIVE_VIEW};
use crate::{permission, stock, taking, Outcome};

fn picture() -> RequestId { RequestId(Word::Picture.get()) }

pub fn nothing() -> Outcome { 0 }

pub fn waiting() -> Outcome { stock::outcome_of_waiting() }

/// Event `0x15`, state 10.
pub fn next_development() -> Outcome {
    let picture = picture();
    stock::remember_event_number();
    if Word::EventNumber.get() == stock::single_press().0 { Word::OwnEventCame.set(1); }
    permit(picture)
}

/// Event `0x15`, state 11.
pub fn next_development_with_live_view() -> Outcome {
    let picture = picture();
    stock::remember_event_number();
    Word::OwnEventCame.set(1);
    permit(picture)
}

fn permit(picture: RequestId) -> Outcome {
    let permits = if Word::PermitMode.get() != 0 { Word::Permitted.get() != 1 } else { permission::machine_3_permits(|| picture) };
    if permits { permission::open(|| picture); }
    if Word::PermitOpen.get() == 1 { permission::give(picture); }
    0
}

pub fn can_be_shown() -> Outcome {
    if Word::Word3ed4.get() == 1 { return 0; }
    if stock::live_view_follows() {
        Word::ShowLater.set(1);
    } else {
        stock::notify(Notice::CanBeShown, stock::single_press());
    }
    0
}

/// Event `0x17`, state 11.
pub fn can_be_shown_with_live_view() -> Outcome {
    if Word::Word3ed4.get() != 1 { stock::notify(Notice::CanBeShown, stock::single_press()); }
    waiting()
}

pub fn developed() -> Outcome {
    let picture = picture();
    stock::mark(picture, Mark::Developed);
    stock::notify(Notice::Developed, picture);
    0
}

pub fn developed_with_live_view() -> Outcome {
    developed();
    waiting()
}

pub fn step_19() -> Outcome {
    let picture = picture();
    if stock::ask(Ask::IsAtRest) != 1 {
        stock::ask(Ask::Step20(picture));
        stock::ask(Ask::Step15(picture));
    }
    0
}

pub fn saved() -> Outcome {
    let saved = picture();
    stock::remember_saved(saved);
    stock::correct_count();
    let developed = stock::take_mark(saved, Mark::Developed);
    if stock::single_press() == picture() { stock::ask_free_space(Word::FreeSpaceKnown); }
    if developed { stock::notify(Notice::Saved, saved); }
    0
}

/// Event `0x1b`, state 2: a file of the picture before, during the next exposure.
pub fn saved_while_exposing() -> Outcome {
    let saved = picture();
    stock::remember_saved(saved);
    stock::correct_count();
    if stock::take_mark(saved, Mark::Developed) { stock::notify(Notice::Saved, saved); }
    if stock::single_press() == picture() {
        Word::Word3eb8.set(1);
        stock::ask_free_space(Word::FreeSpaceKnown);
    }
    0
}

/// Event `0x1b`, state 3.
pub fn saved_after_the_raw_frame() -> Outcome {
    saved_while_exposing();
    if stock::live_view_follows() && stock::live_view_is_due() { taking::begin_live_view(); }
    0
}

/// Event `0x1f`: the end of a picture that is not the newest.
pub fn earlier_ended() -> Outcome {
    let ended = picture();
    stock::notify_end(ended);
    stock::forget_request(picture());
    stock::dd86a4(picture());
    if stock::dd74e0() != 0 { stock::ask(Ask::Step20(ended)); }
    0
}

/// Event `0x1f`, state 11.
pub fn earlier_ended_with_live_view() -> Outcome {
    earlier_ended();
    waiting()
}

pub fn saved_with_live_view() -> Outcome {
    saved();
    waiting()
}

pub fn free_space() -> Outcome {
    stock::store_free_space();
    stock::count_pictures_left();
    Word::FreeSpaceKnown.set(1);
    0
}

/// Event `0x23`, state 10. It comes several times before live view runs.
pub fn live_view() -> Outcome {
    let runs = stock::ask_return(Return::IsComplete) == 1;
    stock::ask(Ask::IsAtRest);
    if !runs {
        permit_waiting_development();
        return 0;
    }
    if display_follows() { Word::DisplayFollows.set(1); }
    if Word::DisplayFollows.get() != 1 { return 0; }

    if Word::Word4e94.get() != Setting::WordFc.get() { stock::df10a0(); }
    Word::DisplayAsked.set(0);
    Word::DisplayFollows.set(0);
    Word::View.set(LIVE_VIEW);
    stock::set_display_timing(stock::select_display_mode(Setting::Word7c.get()));
    if Setting::WordFc.get() == 2 {
        stock::enter(State::State18);
        Word::Word4e9c.set(0);
        stock::ded4a0();
        return 0;
    }
    stock::dd721c();
    Word::Word35ec.set(Word::Word35ec.get() & !4);
    if !stock::live_view_follows() || Word::EndShow.get() == 1 { end_show(); }
    if Word::Word3ed4.get() != 1 {
        if Word::Shown.get() != 1 && Word::ShowLater.get() == 1 { stock::notify(Notice::CanBeShown, stock::single_press()); }
        stock::notify(Notice::LiveViewRuns, stock::single_press());
    }
    if Word::NextPress.get() != 1 {
        stock::enter(State::End);
    } else if machine_3_rests() {
        begin_next_press();
    } else {
        stock::enter(State::State16);
    }
    waiting()
}

/// Event `0x23`, state 11.
pub fn machine_3_with_live_view() -> Outcome {
    stock::ask(Ask::IsAtRest);
    permit_waiting_development();
    waiting()
}

fn permit_waiting_development() {
    if Word::Machine3Answer.get() == 1 && Word::Permitted.get() != 1 {
        Word::Permitted.set(1);
        stock::permit_development(RequestId(Word::EventNumber.get()));
    }
}

/// Whether the display's part is over or not needed.
fn display_follows() -> bool {
    if Word::DisplayAsked.get() == 1 { return stock::display_answer() == 0; }
    stock::release_stabilizer();
    Word::Word4cd4.set(0);
    let second = || Word::NextPress.get() == 1 && Word::Word4cbc.get() == 1;
    if stock::live_view_follows() {
        stock::ask_display(13);
        return true;
    }
    if Word::Word3eb4.get() == 1 || Word::Word4cb4.get() == 1 || second() {
        stock::ask_display(13);
        if !second() { return true; }
        stock::dd9534();
    } else {
        stock::ask_display(11);
    }
    Word::DisplayAsked.set(1);
    false
}

/// Ends the interface's request `0x209`, which ends a picture that is still shown.
fn end_show() {
    stock::notify(Notice::ShowEnded, stock::single_press());
    stock::notify(Notice::Done, stock::show_request());
    stock::forget_show_request();
}

fn machine_3_rests() -> bool {
    if stock::ask(Ask::IsAtRest) == 1 { return true; }
    stock::ask(Ask::Step20(stock::single_press()));
    stock::ask(Ask::Step13(stock::single_press()));
    Word::Machine3Answer.get() == 2
}

fn begin_next_press() {
    stock::enter(State::State17);
    stock::set_word_3d6c(1);
    stock::notify(Notice::Notice85f, stock::single_press());
    stock::dcfcc4();
    stock::dea4e8();
    if Word::Word4cbc.get() != 1 {
        stock::dd94dc();
        Word::Word4cbc.set(1);
    }
}

/// Event `0x1e`, state 11.
pub fn end() -> Outcome {
    if !machine_3_rests() {
        stock::enter(State::Machine3);
        return waiting();
    }
    end_with_free_space(picture)
}

/// Event `0x23`, state 12.
pub fn end_after_machine_3() -> Outcome {
    if stock::ask(Ask::IsAtRest) != 1 { return waiting(); }
    end_with_free_space(stock::oldest_press)
}

/// Event `0x1c`, state 15. The table leads to state 0.
pub fn end_after_free_space() -> Outcome {
    free_space();
    end_picture(|| RequestId(Word::EndingNumber.get()))
}

fn end_with_free_space(picture: impl Fn() -> RequestId) -> Outcome {
    if Word::FreeSpaceKnown.get() != 1 && (Word::Word4cb4.get() != 1 || Word::Word4e60.get() != 1) {
        stock::enter(State::FreeSpace);
        stock::remember_ending(picture());
        return waiting();
    }
    stock::enter(State::AtRest);
    end_picture(picture)
}

fn end_picture(picture: impl Fn() -> RequestId) -> Outcome {
    stock::notify_end(picture());
    if Word::Outcome.get() == 1 { stock::close_series(); }
    stock::clear_pictures();
    stock::ask(Ask::Step21(stock::single_press()));
    stock::forget_request(picture());
    1
}
