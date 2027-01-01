//! The start of a picture's operation on its task, and what that task says of it.

use super::picture_order_stock::{FROM_OPERATION, MESSAGES, MESSAGE_ROW};
use super::pictures::{Bracket, Class, Picture, TAKEN};
use super::shared::{Address32, ByteOffset};

/// Each task's number in the kernel, and two words of its own.
const TASKS: Address32 = Address32(0x00e8_a204);
const TASK_ROW: u32 = 12;
/// An operation's context: the picture's state, the operation, two words, and how its task waits.
const CONTEXTS: Address32 = Address32(0x0157_dd40);
const CONTEXT_BYTES: u32 = 84;
const CONTEXT_AMOUNT: u32 = 201;
const CONTEXT_OPERATION: ByteOffset = ByteOffset(4);
const CONTEXT_TASK: ByteOffset = ByteOffset(0x34);
const CONTEXT_GROUP: ByteOffset = ByteOffset(0x4c);
const CONTEXT_TAKEN: ByteOffset = ByteOffset(0x50);
/// The task that runs the order.
const ORDER_TASK: Address32 = Address32(0x0157_bdf0);
const FRAMES_TAKEN: Address32 = Address32(0x0159_5af8);
/// Its own entry, by which the task calls it.
const SAYS: Address32 = Address32(0x00e6_ebf0);

const START: u16 = 0x1b00;
const START_KIND: u32 = 5;
const NO_EVENT: u32 = u32::MAX;
const MESSAGE_OPERATION_SAYS: ByteOffset = ByteOffset(4);
const MESSAGE_EVENT: ByteOffset = ByteOffset(12);

const GROUP: u32 = 0x323c;
const GEOMETRY: u32 = 0x88;
const GEOMETRY_WORDS: u32 = 14;
const LAST_FRAME: u32 = 0x2fb0;
const SERIES_GOES_ON: u32 = 0x27c8;
/// A multiple exposure goes on, and files are made.
const CARRIES: [u32; 2] = [0x2740, 0x2748];
const DRIVE: u32 = 0x4a8;
const THRESHOLD: u32 = 0x66c;

/// What a multiple exposure's first frame leaves for the next: whether it did, and where each part lies here and in a state.
const CARRIED: Address32 = Address32(0x0159_67b4);
const CARRIED_LEVELS: Address32 = Address32(0x0158_3712);
const CARRIED_COLOUR: Address32 = Address32(0x0158_371e);
const CARRIED_WORD: Address32 = Address32(0x0158_3724);
const CARRIED_SENSITIVITY: Address32 = Address32(0x0158_3728);
const LEVELS: [u32; 6] = [0x2224, 0x2226, 0x2228, 0x2230, 0x2232, 0x2234];
const COLOUR: [u32; 3] = [0x71c, 0x71e, 0x720];
const WORD: u32 = 0x1658;
const SENSITIVITY: u32 = 0x732;
const LAST_SENSITIVITY: u32 = 0x2244;

const ABOVE_THE_FIRST: u32 = 8;
const ABOVE_THE_LAST: u32 = 9;

/// As the kernel takes it.
#[repr(C)]
struct Message {
    code: u16,
    from: u8,
    to: u8,
    bytes: u32,
    data: *const u32,
}

unsafe extern "C" {
    fn xm1_pictures_prepare_recording(picture: u32, which: u32);
    fn xm1_pictures_add_bracket_picture();
    fn xm1_pictures_give_back_references(picture: u32);
    fn xm1_pictures_background_of(picture: u32) -> Address32;
    fn xm1_pictures_clear_background(context: Address32);
    fn xm1_pictures_first_multiple(picture: u32) -> Picture;
    fn xm1_pictures_oldest_multiple(picture: u32) -> Picture;
    fn xm1_pictures_copy_settings(to: Picture, from: Picture);
    fn xm1_pictures_find_threshold(sensitivity: u32) -> u32;
    fn xm1_pictures_send(task: u32, message: *const Message) -> u32;
    fn xm1_pictures_this_task() -> u32;
    fn xm1_pictures_not_sent();
    fn xm1_develop_finish_trace(operation: u32, phase: u32);
}

/// The row of the operation's task.
fn task(operation: u32) -> Option<Address32> {
    let row = match operation {
        1 | 2 | 6..=9 | 0x13 | 0x14 | 0x25 => 0,
        0xc..=0xf => 1,
        0x10 | 0x11 => 2,
        0xa | 0xb | 0x15..=0x1a => 3,
        0x26..=0x2a => 4,
        0x2b..=0x2d => 5,
        0x2e..=0x30 => 6,
        0x21..=0x23 => 7,
        0x20 => 8,
        0 | 0x1b..=0x1f => 9,
        0x24 => 10,
        0x12 => 11,
        _ => return None,
    };
    Some(TASKS.offset(ByteOffset(row * TASK_ROW)))
}

fn send(to: u32, message: &Message) -> u32 {
    unsafe { xm1_pictures_send(to, message) }
}

fn take_context() -> Option<Address32> {
    let context = (0..CONTEXT_AMOUNT).map(|at| CONTEXTS.offset(ByteOffset(at * CONTEXT_BYTES))).find(|context| unsafe { context.offset(CONTEXT_TAKEN).word() } == 0)?;
    unsafe { context.offset(CONTEXT_TAKEN).write_word(1) };
    Some(context)
}

impl Picture {
    fn context(self) -> Option<Address32> {
        if matches!(self.class(), Class::Mode29 | Class::Mode44) {
            return Some(unsafe { xm1_pictures_background_of(self.0) });
        }
        let context = take_context()?;
        unsafe {
            xm1_pictures_clear_background(context);
            context.offset(CONTEXT_GROUP).write_word(self.word(GROUP));
        }
        Some(context)
    }

    fn give_geometry(self) {
        for back in 1..=2 {
            let Some(other) = self.last().and_then(|last| last.before(back, TAKEN)) else { continue };
            for at in 0..GEOMETRY_WORDS {
                unsafe { other.at(GEOMETRY + 4 * at).write_word(self.word(GEOMETRY + 4 * at)) };
            }
        }
    }

    fn prepare(self, operation: u32) {
        match operation {
            1 | 2 => unsafe { xm1_pictures_prepare_recording(self.0, operation) },
            6 if self.begins_bracket() => unsafe {
                xm1_pictures_add_bracket_picture();
                xm1_pictures_add_bracket_picture();
            },
            0x15 if self.begins_bracket() => self.give_geometry(),
            0x1c => unsafe { xm1_pictures_give_back_references(self.0) },
            0x2e..=0x30 if self.class() == Class::Series && self.frame() > self.word(LAST_FRAME) => unsafe { self.at(SERIES_GOES_ON).write_word(0) },
            _ => {}
        }
    }
    /// The one exposure from which a bracket develops its pictures.
    fn begins_bracket(self) -> bool {
        self.bracket() == Bracket::OneExposure && self.frame() == 1
    }

    /// The state the operation adds this frame to, and how many it has.
    fn multiple(self) -> (Address32, u32) {
        unsafe {
            let first = xm1_pictures_first_multiple(self.0);
            let taken = FRAMES_TAKEN.half();
            xm1_pictures_copy_settings(xm1_pictures_oldest_multiple(self.0), xm1_pictures_first_multiple(self.0));
            (first.at(0), taken.into())
        }
    }

    pub(super) fn start(self, operation: u32) {
        let Some(context) = self.context() else { return };
        unsafe { context.write_word(self.at(0).0) };
        let Some(task) = task(operation) else { return };
        let (operand, frames) = if operation == 0x1f { self.multiple() } else { (Address32(0), 0) };
        self.prepare(operation);
        let row = [0, 4, 8].map(|at| unsafe { task.offset(ByteOffset(at)).word() });
        let data = [context.0, operation, SAYS.0, START_KIND, 0, operand.0, frames, row[0], row[1], row[2], 0, 0, 0, 0, 0, 0];
        unsafe {
            let message = Message { code: START, from: xm1_pictures_this_task() as u8, to: row[0] as u8, bytes: size_of_val(&data) as u32, data: data.as_ptr() };
            xm1_develop_finish_trace(operation, 0);
            send(row[0], &message);
        }
    }
}

/// The event of what an operation says; the table's last row stands for the rest.
fn event(says: u32) -> u32 {
    let mut row = MESSAGES;
    unsafe {
        while row.half() != 0 && (row.half() != FROM_OPERATION || row.offset(MESSAGE_OPERATION_SAYS).word() != says) {
            row = row.offset(MESSAGE_ROW);
        }
        row.offset(MESSAGE_EVENT).word()
    }
}

fn carry(state: Address32) {
    let field = |at| state.offset(ByteOffset(at));
    unsafe {
        CARRIED.write_byte(1);
        for (at, from) in (0..).zip(LEVELS) {
            CARRIED_LEVELS.offset(ByteOffset(2 * at)).write_half(field(from).half());
        }
        for (at, from) in (0..).zip(COLOUR) {
            CARRIED_COLOUR.offset(ByteOffset(2 * at)).write_half(field(from).half());
        }
        CARRIED_WORD.write_word(field(WORD).word());
        CARRIED_SENSITIVITY.write_half(field(SENSITIVITY).half());
    }
}

fn take_carried(state: Address32) {
    let field = |at| state.offset(ByteOffset(at));
    unsafe {
        for (at, to) in (0..).zip(LEVELS) {
            field(to).write_half(CARRIED_LEVELS.offset(ByteOffset(2 * at)).half());
        }
        field(WORD).write_word(CARRIED_WORD.word());
        if !matches!(field(DRIVE).word(), 4 | 6) {
            let sensitivity = CARRIED_SENSITIVITY.half();
            field(LAST_SENSITIVITY).write_half(sensitivity);
            field(SENSITIVITY).write_half(sensitivity);
            field(THRESHOLD).write_word(xm1_pictures_find_threshold(sensitivity.into()));
        }
        for (at, to) in (0..).zip(COLOUR) {
            field(to).write_half(CARRIED_COLOUR.offset(ByteOffset(2 * at)).half());
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_pictures_start_operation(picture: u32, operation: u32) {
    Picture(picture).start(operation);
}

/// Called on the operation's task.
#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_pictures_operation_says(context: Address32, says: u32, result: u32) {
    unsafe {
        let state = Address32(context.word());
        let carries = |value| CARRIES.map(|field| state.offset(ByteOffset(field)).word() == value);
        if event(says) == NO_EVENT {
            match says {
                ABOVE_THE_FIRST if carries(0) == [true; 2] && CARRIED.byte() == 1 => take_carried(state),
                ABOVE_THE_LAST if carries(1) != [false; 2] => carry(state),
                _ => {}
            }
            return;
        }
        let result = match result {
            0 | 5 | 6 => 0,
            1 | 2 | 4 | 7 => result,
            _ => 2,
        };
        let data = [context.0, state.0, result, says, context.offset(CONTEXT_OPERATION).word()];
        let order = ORDER_TASK.word();
        let message = Message { code: FROM_OPERATION, from: context.offset(CONTEXT_TASK).byte(), to: order as u8, bytes: size_of_val(&data) as u32, data: data.as_ptr() };
        if send(order, &message) != 0 {
            xm1_pictures_not_sent();
        }
    }
}
