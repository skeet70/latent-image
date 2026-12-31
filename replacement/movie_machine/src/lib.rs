//! Our handlers for the machine of the recording task (3) that records a clip: from the request to the closed file. The
//! machine and its table stay stock's. The file, the engine and the sound are behind the clip writer's eight entries.
#![no_std]

mod answers;
mod ending;
mod entries;
mod frames;
mod memory;
mod pictures;
mod requests;
mod setup;
mod stock;

xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::MovieMachine);

/// 1 tells the machine that the clip has ended.
type Outcome = u32;
const GOES_ON: Outcome = 0;
const ENDED: Outcome = 1;
