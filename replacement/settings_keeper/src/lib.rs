//! Keeps the settings between the settings task, which notes and applies them, and the media task, which has the card.
#![cfg_attr(not(test), no_std)]

mod bank;
mod desk;
mod keeper;
mod wake;

pub use bank::{Custom, EntryName, Payload, Reply, Request, Shown};
pub use desk::{Desk, Event};
pub use keeper::{Body, Keeper};
pub use wake::Wake;

#[cfg(test)]
mod tests;
