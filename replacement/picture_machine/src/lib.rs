//! Our handlers for the machine of the recording task (3) that follows a single picture, each entered by its word in
//! stock's table of machine 20.
#![no_std]

mod closing;
mod entries;
mod permission;
mod record;
mod stock;
mod taking;

/// The dispatcher passes it on.
type Outcome = u32;
