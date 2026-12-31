//! What moves in the lens: focus, aperture and the start, with the readings that follow a movement.
#![cfg_attr(target_arch = "arm", no_std)]
#![cfg_attr(not(target_arch = "arm"), allow(dead_code))]

mod aim;
mod bookkeeping;
mod drive;
mod focus_requests;
mod memory;
mod reading;
mod start;
#[allow(dead_code)]
#[path = "../../lens_requests/src/request.rs"]
mod request;
#[allow(dead_code)]
#[path = "../../lens_link/src/shared.rs"]
mod shared;

#[cfg(target_arch = "arm")]
mod stock;
mod task;
