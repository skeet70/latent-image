//! The records of stock's pictures under [`super::picture_order`].

use super::picture_order::{advance, Condition, Event, Mark, Picture, Place, Source, Tables};
use super::shared::{Address32, ByteOffset};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

unsafe extern "C" {
    fn xm1_pipeline_order_state(picture: u32) -> Address32;
    fn xm1_pipeline_order_set_conditions(picture: u32);
    fn xm1_pipeline_order_start(picture: u32, event: u32);
    fn xm1_develop_enter_critical() -> u32;
    fn xm1_develop_leave_critical(token: u32);
    fn xm1_develop_settle_picture(picture: u32);
    fn xm1_develop_failed_in(picture: u32);
    static xm1_pipeline_order_failed: FailedOperations;
}

pub(super) const PICTURES: usize = 201;
/// By picture, a bit for each operation, numbered by half its start's event.
pub(super) type FailedOperations = [[AtomicU32; FAILED_WORDS]; PICTURES];
pub(super) const FAILED_WORDS: usize = 4;

const RECORDS: Address32 = Address32(0x0159_65f0);
const RECORD_BYTES: u32 = 464;
const CONDITIONS: ByteOffset = ByteOffset(0x304);
const EXPECTED: ByteOffset = ByteOffset(0x30c);
const REACHED: ByteOffset = ByteOffset(0x328);
const WAITING: ByteOffset = ByteOffset(0x344);
const EVENT_WORDS: u32 = 7;
/// 217 events in all.
const LAST_WORD: u32 = (1 << 25) - 1;
const WORD: u32 = 4;

/// How many files the picture has begun to save and how many it has ended.
pub(super) const FILES_BEGUN: ByteOffset = ByteOffset(0x3a8);
pub(super) const FILES_ENDED: ByteOffset = ByteOffset(0x3a9);
/// The operations that save the JPEG, the second JPEG and the RAF, by their starts.
const SAVES: [Event; 3] = [Event(62), Event(64), Event(66)];

/// Also of a dropped picture. Its start is tried again until no operation runs.
const PICTURE_ENDED: Event = Event(210);

const STATE_STEP: ByteOffset = ByteOffset(0x27cc);
const DROPPED: u32 = 2;

pub(super) fn with_critical(body: impl FnOnce()) {
    let token = unsafe { xm1_develop_enter_critical() };
    body();
    unsafe { xm1_develop_leave_critical(token) };
}

/// Operations on several tasks and the order change the same word.
fn change(word: &AtomicU32, new: impl FnOnce(u32) -> u32) {
    with_critical(|| word.store(new(word.load(Relaxed)), Relaxed));
}

pub(super) fn picture_record(picture: u32) -> Address32 {
    RECORDS.offset(ByteOffset(picture.wrapping_mul(RECORD_BYTES)))
}

pub(super) unsafe fn holds_condition(picture: u32, condition: u32) -> bool {
    let word = picture_record(picture).offset(CONDITIONS).offset(ByteOffset(condition / 32 * 4));
    unsafe { word.word() & 1 << (condition % 32) != 0 }
}

pub(super) unsafe fn reached_event(picture: u32, event: u32) -> bool {
    let word = picture_record(picture).offset(REACHED).offset(ByteOffset(event / 32 * 4));
    unsafe { word.word() & 1 << (event % 32) != 0 }
}

/// Something it expects has not come.
pub(super) fn expects_more(picture: u32) -> bool {
    let word = |set: ByteOffset, at: u32| unsafe { picture_record(picture).offset(set).offset(ByteOffset(at * WORD)).word() };
    (0..EVENT_WORDS).any(|at| word(EXPECTED, at) & !word(REACHED, at) & if at + 1 == EVENT_WORDS { LAST_WORD } else { u32::MAX } != 0)
}

fn put_event(picture: u32, events: ByteOffset, event: u32, set: bool) {
    let word = picture_record(picture).offset(events).offset(ByteOffset(event / 32 * 4));
    let bit = 1 << (event % 32);
    with_critical(|| unsafe { word.write_word(if set { word.word() | bit } else { word.word() & !bit }) });
}
pub(super) fn mark_reached(picture: u32, event: u32) {
    put_event(picture, REACHED, event, true);
}
/// It has begun, and waits no more.
pub(super) fn settle(picture: u32, event: u32) {
    mark_reached(picture, event);
    put_event(picture, WAITING, event, false);
}
pub(super) fn postpone(picture: u32, event: u32) {
    put_event(picture, WAITING, event, true);
}

/// The event of each message: code, kind, operation, event, action.
pub(super) const MESSAGES: Address32 = Address32(0x00e8_a928);
pub(super) const MESSAGE_ROW: ByteOffset = ByteOffset(20);
pub(super) const FROM_OPERATION: u16 = 0x9b00;
const OPERATION_ENDED: u32 = 254;
const ANY_OPERATION: u32 = 51;

/// The steps of each operation: its number, its list of commands.
const OPERATIONS: Address32 = Address32(0x00ea_4870);
const NO_OPERATION: u32 = 51;
const NO_COMMAND: u32 = 128;

/// What a command reports: command, the message at its start and at its end, four more words, the kind of the row.
const COMMANDS: Address32 = Address32(0x00ea_6738);
const COMMAND_ROW: ByteOffset = ByteOffset(52);
const DEVELOP_COMMAND: u32 = 13;

const TABLES: Tables = Tables { kinds: Place(0x00e8_a850), features: Place(0x00e8_a5bc), classes: Place(0x00e8_c918) };

/// The event of the message `kind` that `operation` sends, or that any operation may send.
fn event_of(kind: u32, operation: u32) -> Option<Event> {
    let mut row = MESSAGES;
    loop {
        let [code, sent, sender, event] = [0, 4, 8, 12].map(|field| unsafe { row.offset(ByteOffset(field)).word() });
        match code as u16 {
            0 => return None,
            FROM_OPERATION if sent == kind && sender == operation => return (event != u32::MAX).then_some(Event(event)),
            _ => row = row.offset(MESSAGE_ROW),
        }
    }
}

fn operation_of(end: Event) -> Option<u32> {
    let mut row = MESSAGES;
    loop {
        let [code, sent, sender, event] = [0, 4, 8, 12].map(|field| unsafe { row.offset(ByteOffset(field)).word() });
        match code as u16 {
            0 => return None,
            FROM_OPERATION if sent == OPERATION_ENDED && event == end.0 => return Some(sender),
            _ => row = row.offset(MESSAGE_ROW),
        }
    }
}

/// The events the steps of the operation that ends with `end` report on their way.
fn marks_of(end: Event, mut mark: impl FnMut(Event)) {
    let Some(ending) = operation_of(end) else { return };
    let mut row = OPERATIONS;
    loop {
        match unsafe { row.word() } {
            NO_OPERATION => return,
            operation if operation == ending => break,
            _ => row = row.offset(ByteOffset(8)),
        }
    }
    let mut step = Address32(unsafe { row.offset(ByteOffset(WORD)).word() });
    loop {
        let command = unsafe { step.word() };
        if command == NO_COMMAND {
            return;
        }
        for kind in messages_of(command).into_iter().flatten() {
            if let Some(event) = event_of(kind, ANY_OPERATION) {
                mark(event);
            }
        }
        step = step.offset(ByteOffset(WORD));
    }
}

/// The messages at the start and at the end of `command`.
fn messages_of(command: u32) -> Option<[u32; 2]> {
    let mut row = COMMANDS;
    loop {
        let [listed, start, end, kind] = [0, 4, 8, 28].map(|field| unsafe { row.offset(ByteOffset(field)).word() });
        if kind == DEVELOP_COMMAND && (listed == command || listed == NO_COMMAND) {
            return (listed == command).then_some([start, end]);
        }
        row = row.offset(COMMAND_ROW);
    }
}

pub(crate) unsafe fn picture_of(state: Address32) -> u32 {
    const PICTURE_STATES: Address32 = Address32(0x0157_dd3c);
    const STATE_BYTES: u32 = 0x326c;
    state.0.wrapping_sub(unsafe { PICTURE_STATES.word() }) / STATE_BYTES
}

/// `operation` cannot give its result, in the picture with this `state`. It still has to report its end. From the operation's own
/// task.
pub(crate) unsafe fn operation_failed(state: Address32, operation: u32) {
    if unsafe { state.offset(STATE_STEP).word() } == DROPPED {
        return;
    }
    let picture = unsafe { picture_of(state) };
    unsafe { xm1_develop_failed_in(picture) };
    if let Some(end) = event_of(OPERATION_ENDED, operation) {
        keep_failed(picture, end.0 / 2);
    }
}

fn keep_failed(picture: u32, number: u32) {
    let failed = unsafe { &xm1_pipeline_order_failed }.get(picture as usize);
    if let Some(word) = failed.and_then(|words| words.get(number as usize / 32)) {
        change(word, |failed| failed | 1 << (number % 32));
    }
}

struct Memory;

impl Source for Memory {
    fn word(&self, at: Place) -> u32 {
        unsafe { Address32(at.0).word() }
    }
}

struct Record {
    index: u32,
    record: Address32,
    state: Address32,
    failed: bool,
    lost: [u32; EVENT_WORDS as usize],
}

impl Record {
    /// A failure counts while the start of its operation is reached. What is left of an earlier picture goes.
    fn read_failures(&mut self) {
        let Some(words) = (unsafe { &xm1_pipeline_order_failed }).get(self.index as usize) else { return };
        for (word, base) in words.iter().zip((0..).step_by(32)) {
            let mut rest = word.load(Relaxed);
            while rest != 0 {
                let bit = rest & rest.wrapping_neg();
                rest ^= bit;
                let start = Event(2 * (base + bit.trailing_zeros()));
                if self.reached(start) {
                    self.failed = true;
                    self.lose_operation(start);
                } else {
                    change(word, |failed| failed & !bit);
                }
            }
        }
    }

    fn slot(&self, set: ByteOffset, member: u32) -> (Address32, u32) {
        (self.record.offset(set).offset(ByteOffset(member / 32 * 4)), 1 << (member % 32))
    }
    fn has(&self, set: ByteOffset, member: u32) -> bool {
        let (word, bit) = self.slot(set, member);
        unsafe { word.word() & bit != 0 }
    }
    fn put(&mut self, set: ByteOffset, member: u32, present: bool) {
        let (word, bit) = self.slot(set, member);
        unsafe { word.write_word(if present { word.word() | bit } else { word.word() & !bit }) };
    }
    fn clear(&mut self, set: ByteOffset) {
        for index in 0..EVENT_WORDS {
            unsafe { self.record.offset(set).offset(ByteOffset(index * 4)).write_word(0) };
        }
    }
}

fn set_of(mark: Mark) -> ByteOffset {
    match mark {
        Mark::Expected => EXPECTED,
        Mark::Waiting => WAITING,
    }
}

impl Picture for Record {
    fn holds(&self, condition: Condition) -> bool {
        self.has(CONDITIONS, condition.0)
    }
    fn reached(&self, event: Event) -> bool {
        self.has(REACHED, event.0)
    }
    fn failed(&self) -> bool {
        self.failed
    }
    fn lost(&self, event: Event) -> bool {
        self.lost.get(event.0 as usize / 32).is_some_and(|word| word & 1 << (event.0 % 32) != 0)
    }
    fn dropped(&self) -> bool {
        unsafe { self.state.offset(STATE_STEP).word() == DROPPED }
    }
    fn mark(&mut self, mark: Mark, event: Event) {
        self.put(set_of(mark), event.0, true);
    }
    fn unmark(&mut self, mark: Mark, event: Event) {
        self.put(set_of(mark), event.0, false);
    }
    fn pass_over(&mut self, event: Event) {
        self.put(REACHED, event.0, true);
        self.put(WAITING, event.0, false);
    }
    fn lose_operation(&mut self, start: Event) {
        let end = Event(start.0 + 1);
        self.lose(end);
        marks_of(end, |mark| self.lose(mark));
    }
    fn give_up(&mut self, start: Event) {
        keep_failed(self.index, start.0 / 2);
        let end = Event(start.0 + 1);
        self.pass_over(start);
        self.pass_over(end);
        marks_of(end, |mark| self.pass_over(mark));
        if SAVES.contains(&start) {
            for count in [FILES_BEGUN, FILES_ENDED] {
                let count = self.record.offset(count);
                unsafe { count.write_byte(count.byte() + 1) };
            }
        }
    }
    fn lose(&mut self, event: Event) {
        if let Some(word) = self.lost.get_mut(event.0 as usize / 32) {
            *word |= 1 << (event.0 % 32);
        }
    }
    fn start(&mut self, event: Event) {
        unsafe { xm1_pipeline_order_start(self.index, event.0) };
        if event == PICTURE_ENDED && self.reached(event) {
            unsafe { xm1_develop_settle_picture(self.index) };
        }
    }
}

/// `0xe85378`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xm1_pipeline_image_order_picture(index: u32) {
    let state = unsafe { xm1_pipeline_order_state(index) };
    unsafe { xm1_pipeline_order_set_conditions(index) };
    let mut record = Record { index, record: picture_record(index), state, failed: false, lost: [0; EVENT_WORDS as usize] };
    record.read_failures();
    record.clear(EXPECTED);
    record.clear(WAITING);
    advance(&Memory, TABLES, &mut record);
}
