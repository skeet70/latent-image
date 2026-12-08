//! Application event decisions independent of the queue and actor storage.

pub const fn is_notification(command: u32) -> bool { command == 0x82e }

/// Advance before posting the notification.
pub const fn next_notification_sequence(issued: u32, consumed: u32) -> Option<u32> {
    if issued == consumed { Some(issued.wrapping_add(1)) } else { None }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EventWords {
    pub command: u32,
    pub argument: u32,
    pub payload: u32,
}

/// The service owns the persistent receive record and any queue packets. Its
/// result includes the record's current words even if the receive failed.
/// Copying those words (including notification accounting) is independent of
/// whether the actor will accept the command. Do not change the raw status.
pub fn receive_blocking(
    service: impl FnOnce() -> (u32, EventWords),
    output: &mut EventWords,
    consumed: &mut u32,
) -> u32 {
    let (status, words) = service();
    *output = words;
    if is_notification(words.command) { *consumed = consumed.wrapping_add(1); }
    status
}

/// A failed receive may still have copied a previous event into the output.
#[inline(always)]
pub fn dispatch<C>(
    context: &mut C,
    held: bool,
    pending: impl FnOnce(&mut C) -> bool,
    receive: impl FnOnce(&mut C) -> u32,
    accept: impl FnOnce(&mut C, bool) -> bool,
) -> bool {
    if !held && pending(context) { true } else { receive(context) == 0 && accept(context, held) }
}

/// Only low commands carry the two modifier bits. Other commands retain the
/// actor's existing command and modifier storage untouched.
#[inline(always)]
pub const fn low_command(command: u32) -> Option<(u32, u16)> {
    let base = command & !0xc0;
    if base < 0x600 { Some((base, (command & 0xc0) as u16)) } else { None }
}
