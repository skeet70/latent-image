//! The camera's answer to a request for a sound of a key or another operation: none, and at once.
#![no_std]

xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::KeySounds);

/// Stock `0x6e62a0`. The UI waits for `done` with its `ticket`, which reaches it as an event.
#[no_mangle]
extern "C" fn xm1_key_sounds_request(_sound: u32, _volume: u32, ticket: u16, done: extern "C" fn(u32)) -> i32 {
    done(ticket.into());
    0
}
