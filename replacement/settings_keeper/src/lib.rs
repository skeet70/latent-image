//! Keeps the settings between the settings task, which notes and applies them, and the media task, which has the card.
#![cfg_attr(not(test), no_std)]

mod desk;
mod keeper;

pub use desk::{Desk, Event};
pub use keeper::{Body, Keeper};

#[cfg(test)]
mod tests;
