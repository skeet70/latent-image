//! Application event decisions independent of the queue and actor storage.

pub const fn is_notification(command: u32) -> bool { command == 0x82e }

/// Advance before posting the notification.
pub const fn next_notification_sequence(issued: u32, consumed: u32) -> Option<u32> {
    if issued == consumed { Some(issued.wrapping_add(1)) } else { None }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventRecord {
    pub command: u32,
    pub argument: u32,
    pub payload: [u8; 68],
}

/// The service owns the persistent receive record and any queue packets. Its
/// result includes the current record even if the receive failed.
/// Copying the record (including notification accounting) is independent of
/// whether the actor will accept the command.
pub fn receive_blocking<'a>(
    service: impl FnOnce() -> (u32, &'a [u8; 76]),
    output: &mut EventRecord,
    consumed: &mut u32,
) -> u32 {
    let (status, record) = service();
    output.command = u32::from_le_bytes(record[..4].try_into().unwrap());
    output.argument = u32::from_le_bytes(record[4..8].try_into().unwrap());
    output.payload.copy_from_slice(&record[8..]);
    if is_notification(output.command) { *consumed = consumed.wrapping_add(1); }
    status
}

/// A blocking adapter can still be waiting; that is not a returned error or
/// an event that the actor may accept.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReceiveStep { Blocked, Returned(u32) }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DispatchStep { Pending, Blocked, ReceiveFailed(u32), Rejected, Accepted }

/// One actor decision. Held input bypasses pending work, and only a successful
/// returned receive reaches command acceptance.
#[inline(always)]
pub fn dispatch_step<C>(
    context: &mut C,
    held: bool,
    pending: impl FnOnce(&mut C) -> bool,
    receive: impl FnOnce(&mut C) -> ReceiveStep,
    accept: impl FnOnce(&mut C, bool) -> bool,
) -> DispatchStep {
    if !held && pending(context) {
        DispatchStep::Pending
    } else {
        match receive(context) {
            ReceiveStep::Blocked => DispatchStep::Blocked,
            ReceiveStep::Returned(0) if accept(context, held) => DispatchStep::Accepted,
            ReceiveStep::Returned(0) => DispatchStep::Rejected,
            ReceiveStep::Returned(status) => DispatchStep::ReceiveFailed(status),
        }
    }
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
    matches!(dispatch_step(context, held, pending, |context| ReceiveStep::Returned(receive(context)), accept),
        DispatchStep::Pending | DispatchStep::Accepted)
}

/// Only low commands carry the two modifier bits. Other commands retain the
/// actor's existing command and modifier storage untouched.
#[inline(always)]
pub const fn low_command(command: u32) -> Option<(u32, u16)> {
    let base = command & !0xc0;
    if base < 0x600 { Some((base, (command & 0xc0) as u16)) } else { None }
}
