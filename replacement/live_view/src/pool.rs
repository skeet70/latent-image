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
