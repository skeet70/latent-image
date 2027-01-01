use core::ptr::{null_mut, read_volatile, write_volatile};

use xm1_picture_sequence::Mode;

use crate::record::{Ask, Mark, Notice, RequestId, Return, Setting, State, Word, LIVE_VIEW};

const RECORD: u32 = 0x0152_6a78;
const MESSAGE_CODE: *const u16 = RECORD as *const u16;
const BYTE_4E64: *mut u8 = (RECORD + 0x4e64) as *mut u8;
/// 1 while the scene recognition of SR+ is on.
const SCENE_RECOGNITION: *const u32 = 0x0091_68d8 as *const u32;
const SCENE_FLAGS: *const u32 = 0x0091_68e0 as *const u32;
const SHAKE_REDUCTION: u32 = 1 << 10;
const MACHINE_20: *mut u16 = 0x0154_5878 as *mut u16;

const SINGLE_PRESS: u32 = 0x206;
const END_SHOW: u32 = 0x209;
const FULL: u32 = 0x87;

extern "C" {
    fn xm1_stock_notify_with_display(notice: u32, number: u32);
    fn xm1_picture_watch_unfollowed_mode();
    /// Refuses the request of the message under way.
    fn xm1_stock_refuse_request();
    fn xm1_stock_post_notice(notice: u32, number: u32) -> u32;
    /// The number of the request with this code and key that is under way.
    fn xm1_stock_request_number(code: u32, key: u32, with_key: u32) -> u32;
    fn xm1_stock_forget_request_of(code: u32, key: u32);
    fn xm1_stock_ask_machine_3(step: u32, number: u32) -> u32;
    fn xm1_stock_mark_picture(number: u32, mark: u32);
    /// 2 takes the first mark away and returns 1 if it was there.
    fn xm1_stock_take_mark(number: u32, how: u32) -> u32;
    fn xm1_stock_remember_saved(number: u32);
    fn xm1_stock_correct_count();
    /// Clears the word once the media task is asked.
    fn xm1_stock_ask_free_space(known: *mut u32);
    fn xm1_stock_store_free_space();
    fn xm1_stock_count_pictures_left();
    fn xm1_stock_ask_machine_53(request: *const [u32; 10], answer: *mut [u32; 3]) -> u32;
    fn xm1_stock_ask_machine_48(request: *const [u32; 2], answer: *mut [u32; 7]) -> u32;
    fn xm1_stock_ask_machine_30(step: u32, settings: u32, review: u32) -> u32;
    fn xm1_stock_live_view_is_due() -> u32;
    fn xm1_stock_review_flag() -> u32;
    fn xm1_stock_start_machine_0(step: u32) -> u32;
    fn xm1_stock_is_in_first_four(value: u32) -> u32;
    fn xm1_stock_set_view_key(how: u32, key: u32);
    fn xm1_stock_remember_event_number();
    fn xm1_stock_choose_step(how: u32, number: u32);
    fn xm1_stock_repeat_notice();
    fn xm1_stock_permit_development(number: u32);
    fn xm1_stock_remember_ending(number: u32);
    fn xm1_stock_outcome_of_waiting() -> u32;
    fn xm1_stock_notify_end(number: u32);
    fn xm1_stock_close_series();
    fn xm1_stock_clear_pictures();
    fn xm1_stock_forget_request(number: u32);
    fn xm1_stock_store_request();
    fn xm1_stock_reset_permission();
    fn xm1_stock_clear_development();
    fn xm1_stock_clear_events();
    fn xm1_stock_dd78b8(flags: u32);
    fn xm1_stock_set_word_3d6c(value: u32);
    fn xm1_stock_df6a24(request: *const [u32; 2], answer: *mut u32) -> u32;
    fn xm1_stock_set_word_4e88(number: u32);
    fn xm1_stock_copy_picture_settings();
    fn xm1_stock_dcd314();
    fn xm1_stock_ask_half_press(request: *const [u32; 2], answer: *mut [u32; 2]) -> u32;
    fn xm1_stock_count_picture(number: u32);
    fn xm1_stock_dcccc4(value: u32);
    fn xm1_stock_start_picture(value: u32);
    fn xm1_stock_dccbb0(bits: u32);
    fn xm1_stock_store_press_with_one();
    fn xm1_stock_dcbafc(value: u32);
    fn xm1_stock_dd93a4() -> u32;
    fn xm1_stock_dd8728();
    fn xm1_stock_dd86a4(number: u32);
    fn xm1_stock_dd74e0() -> u32;
    fn xm1_stock_choose_permit_mode();
    fn xm1_stock_dea0f0();
    fn xm1_stock_display_answer() -> u32;
    fn xm1_stock_ask_stabilizer(command: u32, mode: u32, answer: u32) -> u32;
    fn xm1_stock_ask_display(step: u32, first: u32, second: u32) -> u32;
    fn xm1_stock_dd9534();
    fn xm1_stock_df10a0(step: u32, settings: u32) -> u32;
    fn xm1_stock_select_display_mode(kind: u32, value: u32) -> u32;
    fn xm1_stock_set_display_timing(mode: u32);
    fn xm1_stock_ded4a0(step: u32, settings: u32) -> u32;
    fn xm1_stock_dd721c();
    fn xm1_stock_dcfcc4();
    fn xm1_stock_dea4e8();
    fn xm1_stock_dd94dc();
}

impl Word {
    fn at(self) -> *mut u32 { (RECORD + self as u32) as *mut u32 }
    pub fn get(self) -> u32 { unsafe { read_volatile(self.at()) } }
    pub fn set(self, value: u32) { unsafe { write_volatile(self.at(), value) } }
}

impl Setting {
    pub fn get(self) -> u32 { unsafe { read_volatile((Word::Settings.get() + self as u32) as *const u32) } }
}

pub fn message_code() -> u16 { unsafe { read_volatile(MESSAGE_CODE) } }
pub fn mode_of_next_picture() -> Mode {
    let [recognition, flags] = [SCENE_RECOGNITION, SCENE_FLAGS].map(|word| unsafe { read_volatile(word) });
    Mode::of_next_picture(Setting::Mode.get(), recognition == 1 && flags & SHAKE_REDUCTION != 0)
}
/// The watch ends the request as a fault.
pub fn report_unfollowed_mode() { unsafe { xm1_picture_watch_unfollowed_mode() } }
pub fn refuse_press() { unsafe { xm1_stock_refuse_request() } }
pub fn set_byte_4e64() { unsafe { write_volatile(BYTE_4E64, 1) } }
pub fn enter(state: State) { unsafe { write_volatile(MACHINE_20, state as u16) } }
pub fn live_view_follows() -> bool { Word::ViewAfter.get() == LIVE_VIEW && Word::PressWithOne.get() == 0 }

pub fn notify(notice: Notice, picture: RequestId) { unsafe { xm1_stock_notify_with_display(notice as u32, picture.0) } }
pub fn notify_record_changed() { unsafe { xm1_stock_post_notice(0x82e, 0) }; }
pub fn notify_end(picture: RequestId) { unsafe { xm1_stock_notify_end(picture.0) } }
pub fn repeat_notice() { unsafe { xm1_stock_repeat_notice() } }

pub fn store_request() { unsafe { xm1_stock_store_request() } }
pub fn single_press() -> RequestId { RequestId(unsafe { xm1_stock_request_number(SINGLE_PRESS, FULL, 1) }) }
pub fn oldest_press() -> RequestId { RequestId(unsafe { xm1_stock_request_number(SINGLE_PRESS, FULL, 0) }) }
pub fn show_request() -> RequestId { RequestId(unsafe { xm1_stock_request_number(END_SHOW, FULL, 0) }) }
pub fn forget_show_request() { unsafe { xm1_stock_forget_request_of(END_SHOW, FULL) } }
pub fn forget_request(picture: RequestId) { unsafe { xm1_stock_forget_request(picture.0) } }

pub fn ask(what: Ask) -> u32 {
    let (step, number) = match what {
        Ask::IsAtRest => (25, 0),
        Ask::Step5(picture) => (5, picture.0),
        Ask::Step6(picture) => (6, picture.0),
        Ask::Step13(picture) => (13, picture.0),
        Ask::Step14(picture) => (14, picture.0),
        Ask::Step15(picture) => (15, picture.0),
        Ask::Step20(picture) => (20, picture.0),
        Ask::Step21(picture) => (21, picture.0),
    };
    unsafe { xm1_stock_ask_machine_3(step, number) }
}
/// Asks machine 3 for the step that the settings call for.
pub fn choose_step(picture: RequestId) { unsafe { xm1_stock_choose_step(0, picture.0) } }

fn ask_machine_53(request: &[u32; 10]) -> [u32; 3] {
    let mut answer = [0; 3];
    unsafe { xm1_stock_ask_machine_53(request, &mut answer) };
    answer
}
pub fn machine_53_is_free() -> bool { ask_machine_53(&[5, 0, 0, 0, 0, 0, 0, 0, 0, 0])[0] == 0 }
pub fn tell_machine_53(request: [u32; 10]) { ask_machine_53(&request); }
pub fn ask_machine_48() { unsafe { xm1_stock_ask_machine_48(&[5, 0], null_mut()) }; }
pub fn ask_df6a24() { unsafe { xm1_stock_df6a24(&[4, 0], null_mut()) }; }
pub fn half_press_is_ready() -> bool { unsafe { xm1_stock_ask_half_press(&[2, 0], null_mut()) == 1 } }
pub fn start_machine_0() { unsafe { xm1_stock_start_machine_0(19) }; }

pub fn ask_return(step: Return) -> u32 {
    let (step, settings, review) = match step {
        Return::IsPossible => (0, 0, 0),
        Return::IsComplete => (0x19, Word::Settings.get(), 0),
        Return::BeginPicture => (0x3b, Word::Settings.get(), 0),
        Return::Step43 => (0x43, Word::Settings.get(), Word::ReviewSettings.get()),
        Return::Step44 => (0x44, Word::Settings.get(), Word::ReviewSettings.get()),
    };
    unsafe { xm1_stock_ask_machine_30(step, settings, review) }
}
pub fn live_view_is_due() -> bool { unsafe { xm1_stock_live_view_is_due() != 0 } }
pub fn review_flag() -> u32 { unsafe { xm1_stock_review_flag() } }
pub fn is_in_first_four(value: u32) -> bool { unsafe { xm1_stock_is_in_first_four(value) != 0 } }
pub fn set_view_key() { unsafe { xm1_stock_set_view_key(0, 0x15) } }

pub fn reset_permission() { unsafe { xm1_stock_reset_permission() } }
pub fn copy_picture_settings() { unsafe { xm1_stock_copy_picture_settings() } }
pub fn clear_development() { unsafe { xm1_stock_clear_development() } }
pub fn clear_pictures() { unsafe { xm1_stock_clear_pictures() } }
pub fn clear_events() { unsafe { xm1_stock_clear_events() } }
pub fn start_picture() { unsafe { xm1_stock_start_picture(1) } }
pub fn count_picture(picture: RequestId) { unsafe { xm1_stock_count_picture(picture.0) } }
pub fn correct_count() { unsafe { xm1_stock_correct_count() } }
pub fn store_press_with_one() { unsafe { xm1_stock_store_press_with_one() } }
pub fn choose_permit_mode() { unsafe { xm1_stock_choose_permit_mode() } }
pub fn remember_event_number() { unsafe { xm1_stock_remember_event_number() } }
pub fn permit_development(picture: RequestId) { unsafe { xm1_stock_permit_development(picture.0) } }

pub fn mark(picture: RequestId, mark: Mark) { unsafe { xm1_stock_mark_picture(picture.0, mark as u32) } }
pub fn take_mark(picture: RequestId, mark: Mark) -> bool {
    let how = match mark { Mark::Developed => 2 };
    unsafe { xm1_stock_take_mark(picture.0, how) == 1 }
}
pub fn remember_saved(picture: RequestId) { unsafe { xm1_stock_remember_saved(picture.0) } }
pub fn ask_free_space(known: Word) { unsafe { xm1_stock_ask_free_space(known.at()) } }
pub fn store_free_space() { unsafe { xm1_stock_store_free_space() } }
pub fn count_pictures_left() { unsafe { xm1_stock_count_pictures_left() } }

pub fn ask_display(step: u32) { unsafe { xm1_stock_ask_display(step, 0, 0) }; }
pub fn display_answer() -> u32 { unsafe { xm1_stock_display_answer() } }
pub fn release_stabilizer() { unsafe { xm1_stock_ask_stabilizer(4, 0, 0) }; }
pub fn select_display_mode(value: u32) -> u32 { unsafe { xm1_stock_select_display_mode(0xa3, value) } }
pub fn set_display_timing(mode: u32) { unsafe { xm1_stock_set_display_timing(mode) } }

pub fn remember_ending(picture: RequestId) { unsafe { xm1_stock_remember_ending(picture.0) } }
pub fn outcome_of_waiting() -> u32 { unsafe { xm1_stock_outcome_of_waiting() } }
pub fn close_series() { unsafe { xm1_stock_close_series() } }

// Stock's functions that are not identified, by their address.
pub fn dcbafc(value: u32) { unsafe { xm1_stock_dcbafc(value) } }
pub fn dccbb0() { unsafe { xm1_stock_dccbb0(1) } }
pub fn dcccc4() { unsafe { xm1_stock_dcccc4(0) } }
pub fn dcd314() { unsafe { xm1_stock_dcd314() } }
pub fn dcfcc4() { unsafe { xm1_stock_dcfcc4() } }
pub fn dd721c() { unsafe { xm1_stock_dd721c() } }
pub fn dd78b8(flags: u32) { unsafe { xm1_stock_dd78b8(flags) } }
pub fn dd86a4(picture: RequestId) { unsafe { xm1_stock_dd86a4(picture.0) } }
pub fn dd74e0() -> u32 { unsafe { xm1_stock_dd74e0() } }
pub fn dd8728() { unsafe { xm1_stock_dd8728() } }
pub fn dd93a4() -> u32 { unsafe { xm1_stock_dd93a4() } }
pub fn dd94dc() { unsafe { xm1_stock_dd94dc() } }
pub fn dd9534() { unsafe { xm1_stock_dd9534() } }
pub fn dea0f0() { unsafe { xm1_stock_dea0f0() } }
pub fn dea4e8() { unsafe { xm1_stock_dea4e8() } }
pub fn ded4a0() { unsafe { xm1_stock_ded4a0(4, Word::Settings.get()) }; }
pub fn df10a0() { unsafe { xm1_stock_df10a0(0x19, Word::Settings.get()) }; }
pub fn set_word_3d6c(value: u32) { unsafe { xm1_stock_set_word_3d6c(value) } }
pub fn set_word_4e88(picture: RequestId) { unsafe { xm1_stock_set_word_4e88(picture.0) } }
