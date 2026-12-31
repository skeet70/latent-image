use core::ptr::addr_of;

use crate::answers;
use crate::memory::{write, Settings, Work};

#[repr(C)]
struct Post { code: u16, from: u8, to: u8, bytes: u32, body: *const u32 }

extern "C" {
    fn xm1_stock_this_task() -> u32;
    fn xm1_stock_recording_task() -> u32;
    fn xm1_stock_post(to: u32, post: *const Post) -> u32;
    fn xm1_stock_take_recording_post(post: *const Post);
    fn xm1_stock_e87404();
    fn xm1_stock_post_failed();
    /// Ends the camera's work with a fault.
    fn xm1_stock_stop();
    fn xm1_stock_set_priority(task: u32, priority: u32);
    fn xm1_stock_copy_message(of: u32, to: *mut Message);
    fn xm1_stock_select_work(kind: u32) -> u32;
    fn xm1_stock_settings() -> u32;
    fn xm1_stock_mark(marks: u32, mark: u32);
    fn xm1_stock_clear_marks(marks: u32, count: u32);
    fn xm1_stock_all_is_marked() -> u32;
    fn xm1_stock_release_buffer(buffer: u32);
    fn xm1_stock_is_first_picture() -> u32;
    fn xm1_stock_was_last_picture() -> u32;
    fn xm1_stock_ask_for_pictures();
    fn xm1_stock_request_rest();
    fn xm1_stock_is_empty() -> u32;
    fn xm1_stock_buffers_are_done();
    fn xm1_stock_request_empty();
    fn xm1_stock_end_other_work();
    fn xm1_stock_stop_view();
    fn xm1_stock_forget_work();
    fn xm1_stock_limit_was_reached();
    fn xm1_stock_set_ending(how: u32) -> u32;
    fn xm1_stock_ask_view();
    fn xm1_stock_ask_exposure();
    fn xm1_stock_no_notice(place: *const u8, line: u32, text: *const u8, value: u32);
    fn xm1_stock_fill_tags(settings: u32, first: u32, second: u32, third: u32, last: u32);
    fn xm1_stock_clear_tags(first: u32, second: u32, third: u32, last: u32, value: u32);
    fn xm1_stock_11d5850(value: u32);
    fn xm1_stock_prepare_writer();
    fn xm1_stock_open_work(work: *mut u32, settings: *mut u32);
    fn xm1_stock_clear_picture_settings(settings: u32);
    fn xm1_stock_selected_view() -> u32;
    fn xm1_stock_use_view(view: u32);
    fn xm1_stock_prepare_view();
    fn xm1_stock_watch_work(work: u32, kind: u32);
    fn xm1_stock_e6dff8(work: u32);
    fn xm1_stock_e6e014(work: u32);
    fn xm1_stock_writer_open(kind: u32, request: u32);
    fn xm1_stock_writer_thumbnail(request: u32, shape: u32, picture: u32, work: u32, to: u32);
    fn xm1_stock_writer_start(request: u32);
    fn xm1_stock_writer_code(request: u32);
    fn xm1_stock_writer_stop(request: u32);
    fn xm1_stock_writer_close(request: u32);
    static xm1_stock_frame_place: u8;
    static xm1_stock_no_notice_text: u8;
}

/// The message under way, as the task's other parts copy it.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Message {
    code: u16,
    word_4: [u32; 2],
    /// Of the writer's answers their status.
    pub first: u32,
    pub buffer: u32,
    pub word_14: u32,
    pub width: u32,
    pub height: u32,
    pub turn: u32,
    rest: [u32; 58],
}
const _: () = assert!(core::mem::size_of::<Message>() == 268);

pub fn message() -> Message {
    let mut message = core::mem::MaybeUninit::uninit();
    unsafe {
        xm1_stock_copy_message(0, message.as_mut_ptr());
        message.assume_init()
    }
}
pub fn keep_message(place: u32) { unsafe { xm1_stock_copy_message(0, place as *mut Message) } }

/// What the writer tells the recording task, by its message.
#[repr(u16)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Answer { Started = 0xab00, Opened = 0xab0a, Coded = 0xab0c, Closed = 0xab0d, Again = 0xab0f, Stopped = 0xab13 }

pub fn writer_answer() -> (Option<Answer>, u32) {
    let message = message();
    let known = [Answer::Started, Answer::Opened, Answer::Coded, Answer::Closed, Answer::Again, Answer::Stopped];
    (known.into_iter().find(|&answer| answer as u16 == message.code), message.first)
}

/// Puts the function that takes the writer's answer into its request.
pub fn set_answer(place: u32, answer: Answer) {
    let function: extern "C" fn(u32) = match answer {
        Answer::Opened => answers::xm1_movie_answer_opened,
        Answer::Started => answers::xm1_movie_answer_started,
        Answer::Coded | Answer::Again => answers::xm1_movie_answer_coded,
        Answer::Stopped => answers::xm1_movie_answer_stopped,
        Answer::Closed => answers::xm1_movie_answer_closed,
    };
    write(place, function as usize as u32);
}

pub fn post_answer(answer: Answer, status: u32) {
    unsafe {
        let task = xm1_stock_recording_task();
        let post = Post { code: answer as u16, from: xm1_stock_this_task() as u8, to: task as u8, bytes: 4, body: addr_of!(status) };
        if xm1_stock_post(task, &post) != 0 { xm1_stock_post_failed(); }
    }
}

pub fn ask_recording(code: u16, body: &[u32; 3], bytes: u32) {
    unsafe {
        let task = xm1_stock_recording_task() as u8;
        let post = Post { code, from: task, to: task, bytes, body: if bytes == 0 { core::ptr::null() } else { body.as_ptr() } };
        xm1_stock_take_recording_post(&post);
        xm1_stock_e87404();
    }
}

/// Tells the recording's control.
pub fn notify(work: Work, code: u32) {
    match work.notice() {
        0 => unsafe { xm1_stock_no_notice(&xm1_stock_frame_place, 0, &xm1_stock_no_notice_text, 0) },
        notice => {
            let notice: extern "C" fn(u32, u32, u32) = unsafe { core::mem::transmute(notice as usize) };
            notice(code, crate::memory::Word::File.get(), work.notice_value());
        }
    }
}

pub fn stop() { unsafe { xm1_stock_stop() } }
pub fn set_priority(task: u32, priority: u32) { unsafe { xm1_stock_set_priority(task, priority) } }
pub fn select_work() -> Work { Work(unsafe { xm1_stock_select_work(4) }) }
pub fn settings() -> Settings { Settings(unsafe { xm1_stock_settings() }) }
pub fn mark(work: Work, mark: u32) { unsafe { xm1_stock_mark(work.marks(), mark) } }
pub fn clear_marks(work: Work, count: u32) { unsafe { xm1_stock_clear_marks(work.marks(), count) } }
pub fn all_is_marked() -> bool { unsafe { xm1_stock_all_is_marked() != 0 } }
pub fn release_buffer(buffer: u32) { unsafe { xm1_stock_release_buffer(buffer) } }
pub fn is_first_picture() -> bool { unsafe { xm1_stock_is_first_picture() != 0 } }
pub fn was_last_picture() -> bool { unsafe { xm1_stock_was_last_picture() != 0 } }
pub fn ask_for_pictures() { unsafe { xm1_stock_ask_for_pictures() } }
pub fn request_rest() { unsafe { xm1_stock_request_rest() } }
pub fn is_empty() -> bool { unsafe { xm1_stock_is_empty() != 0 } }
pub fn buffers_are_done() { unsafe { xm1_stock_buffers_are_done() } }
pub fn request_empty() { unsafe { xm1_stock_request_empty() } }
pub fn end_other_work() { unsafe { xm1_stock_end_other_work() } }
pub fn stop_view() { unsafe { xm1_stock_stop_view() } }
pub fn forget_work() { unsafe { xm1_stock_forget_work() } }
pub fn limit_was_reached() { unsafe { xm1_stock_limit_was_reached() } }
pub fn set_ending(how: u32) { unsafe { xm1_stock_set_ending(how) }; }
pub fn ask_view() { unsafe { xm1_stock_ask_view() } }
pub fn ask_exposure() { unsafe { xm1_stock_ask_exposure() } }

pub fn fill_tags(settings: Settings, parts: [u32; 3], last: u32) { unsafe { xm1_stock_fill_tags(settings.0, parts[0], parts[1], parts[2], last) } }
pub fn clear_tags(parts: [u32; 3], last: u32) {
    unsafe {
        xm1_stock_clear_tags(parts[0], parts[1], parts[2], last, 0);
        xm1_stock_11d5850(0);
    }
}

pub fn prepare_writer() { unsafe { xm1_stock_prepare_writer() } }
pub fn open_work() -> (Work, Settings) {
    let (mut work, mut settings) = (0, 0);
    unsafe { xm1_stock_open_work(&mut work, &mut settings) };
    (Work(work), Settings(settings))
}
pub fn clear_picture_settings(settings: Settings) { unsafe { xm1_stock_clear_picture_settings(settings.0) } }
pub fn selected_view() -> u32 { unsafe { xm1_stock_selected_view() } }
pub fn use_view(view: u32) { unsafe { xm1_stock_use_view(view) } }
pub fn prepare_view() { unsafe { xm1_stock_prepare_view() } }
pub fn watch_work(work: Work) { unsafe { xm1_stock_watch_work(work.0, 4) } }
pub fn begin_view(work: Work) {
    unsafe {
        xm1_stock_e6dff8(work.0);
        xm1_stock_e6e014(work.0);
    }
}

pub fn writer_open(request: u32) { unsafe { xm1_stock_writer_open(1, request) } }
/// Thumbnail and start have one request.
pub fn writer_thumbnail(request: u32, shape: u32, picture: u32, work: u32, to: u32) { unsafe { xm1_stock_writer_thumbnail(request, shape, picture, work, to) } }
pub fn writer_start(request: u32) { unsafe { xm1_stock_writer_start(request) } }
pub fn writer_code(request: u32) { unsafe { xm1_stock_writer_code(request) } }
pub fn writer_stop(request: u32) { unsafe { xm1_stock_writer_stop(request) } }
pub fn writer_close(request: u32) { unsafe { xm1_stock_writer_close(request) } }
