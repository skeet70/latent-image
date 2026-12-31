//! The file task of a clip on the camera: `xm1_movie::task` behind the entries of stock's writer, in the recording
//! task's machine frame. The trial's card is stock's file service.
#![no_std]

mod card;
mod devices;
mod messages;
mod stock;
mod tags;

xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::MovieTask);
