//! Frame buffers that change hands between the sensor, the display and the readers.
use crate::state::{Buffer, BufferState, Reduction, Users};

pub fn first(buffers: &[Buffer], state: BufferState) -> Option<&Buffer> { buffers.iter().find(|buffer| buffer.state.get() == state) }

/// The buffer for the next exposure, with its place in the pool. `ahead` says that the sensor is more than one field ahead of the task.
pub fn next(buffers: &[Buffer], ahead: bool, given: BufferState) -> Option<(usize, &Buffer)> {
    for (index, buffer) in buffers.iter().enumerate() {
        if ahead {
            if let Some(newest) = first(buffers, BufferState::NEWEST) { newest.state.set(BufferState::FREE); }
            if buffer.state.get() == BufferState::FILLING {
                buffer.state.set(BufferState::FILLING_AHEAD);
                break;
            }
        } else if buffer.state.get() == BufferState::FILLING {
            return Some((index, buffer));
        }
    }
    let (index, free) = buffers.iter().enumerate().find(|(_, buffer)| buffer.state.get() == BufferState::FREE)?;
    free.state.set(given);
    Some((index, free))
}

/// A second field was read: the filled buffer becomes the newest and the one being filled is filled.
pub fn turn(buffers: &[Buffer], keep: bool, first_fields: u32, second_fields: u32) {
    let old = first(buffers, BufferState::NEWEST);
    if let Some(filled) = first(buffers, BufferState::FILLED) { filled.state.set(if keep { BufferState::NEWEST } else { BufferState::FREE }); }
    if let Some(old) = old { retire(old); }
    let filling = if first_fields > second_fields { BufferState::FILLING_AHEAD } else { BufferState::FILLING };
    if let Some(filling) = first(buffers, filling) { filling.state.set(BufferState::FILLED); }
}

/// The display took over a buffer: `next` is shown and the one shown before leaves.
pub fn show(buffers: &[Buffer], next: BufferState) {
    if let Some(leaving) = first(buffers, BufferState::LEAVING) { leaving.state.set(BufferState::FREE); }
    let shown = first(buffers, BufferState::SHOWN);
    let Some(next) = first(buffers, next) else { return };
    next.state.set(BufferState::SHOWN);
    if let Some(shown) = shown { shown.state.set(BufferState::LEAVING); }
}

/// As [`show`], where an extra stage fills the buffer to show.
pub fn show_processed(buffers: &[Buffer]) {
    if let Some(leaving) = first(buffers, BufferState::LEAVING) {
        leaving.state.set(BufferState::FREE);
        leaving.users.set(leaving.users.get().without(Users::PROCESS));
    }
    let Some(processed) = buffers.iter().find(|buffer| buffer.users.get().any_of(Users::PROCESS_TARGET)) else { return };
    for shown in buffers.iter().filter(|buffer| buffer.state.get() == BufferState::SHOWN) { shown.state.set(BufferState::LEAVING); }
    processed.users.set(processed.users.get().without(Users::PROCESS_TARGET));
    processed.state.set(BufferState::SHOWN);
}

/// What a buffer and a reduction share.
trait Held {
    fn state(&self) -> &crate::Shared<BufferState>;
    fn users(&self) -> &crate::Shared<Users>;
}
impl Held for Buffer {
    fn state(&self) -> &crate::Shared<BufferState> { &self.state }
    fn users(&self) -> &crate::Shared<Users> { &self.users }
}
impl Held for Reduction {
    fn state(&self) -> &crate::Shared<BufferState> { &self.state }
    fn users(&self) -> &crate::Shared<Users> { &self.users }
}

fn retire(held: &impl Held) { held.state().set(if held.users().get().none() { BufferState::FREE } else { BufferState::HELD }); }

fn release_all<T: Held>(all: &[T], user: Users) {
    for held in all.iter().filter(|held| held.users().get().any_of(user)) {
        let left = held.users().get().without(user);
        held.users().set(left);
        if held.state().get() == BufferState::HELD && left.none() { held.state().set(BufferState::FREE); }
    }
}
pub fn release(buffers: &[Buffer], user: Users) { release_all(buffers, user); }
pub fn release_reductions(reductions: &[Reduction], user: Users) { release_all(reductions, user); }

pub fn begin_reduction(reductions: &[Reduction]) -> Option<&Reduction> {
    let free = reductions.iter().find(|reduction| reduction.state.get() == BufferState::FREE)?;
    free.state.set(BufferState::REDUCING);
    Some(free)
}

/// The reductions under way become the newest.
pub fn end_reduction(reductions: &[Reduction]) {
    let old = reductions.iter().find(|reduction| reduction.state.get() == BufferState::REDUCED);
    for reduction in reductions.iter().filter(|reduction| reduction.state.get() == BufferState::REDUCING) { reduction.state.set(BufferState::REDUCED); }
    if let Some(old) = old { retire(old); }
}

fn clear_buffer(buffer: &Buffer) {
    buffer.state.set(BufferState::FREE);
    buffer.width.set(0);
    buffer.height.set(0);
    buffer.users.set(Users::NONE);
}
pub fn clear(buffers: &[Buffer]) { buffers.iter().for_each(clear_buffer); }

/// Clears all but the shown buffer `kept`.
pub fn keep_shown(buffers: &[Buffer], kept: usize) {
    for (index, buffer) in buffers.iter().enumerate() {
        if index == kept { buffer.state.set(BufferState::SHOWN); } else { clear_buffer(buffer); }
    }
}
pub fn clear_reductions(reductions: &[Reduction]) {
    for reduction in reductions {
        reduction.state.set(BufferState::FREE);
        reduction.users.set(Users::NONE);
    }
}
/// As [`clear`], but the sizes stay.
pub fn clear_press(buffers: &[Buffer]) {
    for buffer in buffers {
        buffer.state.set(BufferState::FREE);
        buffer.users.set(Users::NONE);
    }
}

/// Clears the reductions and gives them their places from `memory` on.
pub fn place_reductions(reductions: &[Reduction], memory: u32) {
    const SIZE: u32 = 0x3_2a00;
    const COPIES: [u32; 5] = [0, 0x2_5800, 0x2_ee00, 0x3_1380, 0x3_2280];
    let mut start = memory;
    for reduction in reductions {
        for (address, offset) in reduction.addresses.iter().zip(COPIES) { address.set(start.wrapping_add(offset)); }
        start = start.wrapping_add(SIZE);
    }
    clear_reductions(reductions);
}

/// The buffer for a shot: the one after `previous`, if it is free, else the first that already fills or is free.
pub fn next_for_shot(buffers: &[Buffer], previous: Option<usize>, given: BufferState) -> Option<usize> {
    let index = match previous {
        Some(previous) => {
            let next = if previous + 1 < buffers.len() { previous + 1 } else { 0 };
            if buffers.get(next)?.state.get() != BufferState::FREE { return None; }
            next
        }
        None => match buffers.iter().position(|buffer| buffer.state.get() == BufferState::FILLING) {
            Some(filling) => return Some(filling),
            None => buffers.iter().position(|buffer| buffer.state.get() == BufferState::FREE)?,
        },
    };
    buffers.get(index)?.state.set(given);
    Some(index)
}

/// Shows a shot's buffer. `turning` says that a second field's callback turns the pools at this moment.
pub fn show_shot(buffers: &[Buffer], turning: bool, keep: bool) {
    if let Some(leaving) = first(buffers, BufferState::LEAVING) { leaving.state.set(BufferState::FREE); }
    let next = if turning { BufferState::FILLED } else { BufferState::NEWEST };
    if turning && !keep { return; }
    if let Some(next) = first(buffers, next) { next.state.set(BufferState::SHOWN); }
}

/// The shot's picture leaves the display with the next one that comes.
pub fn leave_shown(buffers: &[Buffer], index: usize) {
    if let Some(buffer) = buffers.get(index).filter(|buffer| buffer.state.get() == BufferState::SHOWN) { buffer.state.set(BufferState::LEAVING); }
}
