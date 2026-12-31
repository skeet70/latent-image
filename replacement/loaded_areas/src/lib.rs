#![no_std]

//! Image 6's three areas on a start from the SD card, where the boot ROM has loaded them with the rest of `ffboot.bin`.
//! They open at the times stock reads them in from the card: other start-up steps rely on finding them closed before.

mod stock;

use stock::{Area, Callback};

/// What stock answers for a closed area without a wait.
const CLOSED: i32 = -50;

/// Takes the areas' semaphores, on which other tasks wait. Zero for the start-up code.
#[no_mangle]
extern "C" fn xm1_areas_start() -> i32 {
    for area in stock::areas() { stock::take(area.semaphore, stock::FOREVER); }
    0
}

/// What the loader reads in one go, and the ticks stock waits for it when it is there already.
const BLOCK: u32 = 0x2_0000;
const BLOCK_TICKS: u32 = 14;

/// The loader's command for image 6: starts the tasks of every area and calls who has waited for it.
#[no_mangle]
extern "C" fn xm1_areas_load() -> i32 {
    let mut read = 0;
    for area in stock::areas().filter(|area| !area.is_open()) {
        let blocks = area.end().div_ceil(BLOCK);
        stock::delay((blocks - read) * BLOCK_TICKS);
        read = blocks;
        for start in area.starts() { start(); }
        area.set_open();
        stock::give(area.semaphore);
        while let Some(callback) = stock::next_waiting(area) { callback(); }
    }
    0
}

fn closed(id: u32) -> Option<&'static Area> { stock::areas().find(|area| area.id == id && !area.is_open()) }

#[no_mangle]
extern "C" fn xm1_area_ready(id: u32, timeout: u32) -> i32 {
    let Some(area) = closed(id) else { return 0 };
    if timeout == 0 { return CLOSED; }
    let status = stock::take(area.semaphore, timeout);
    if status == 0 { stock::give(area.semaphore); }
    status
}

#[no_mangle]
extern "C" fn xm1_area_when_open(id: u32, callback: Callback) -> i32 {
    if !closed(id).is_some_and(|area| stock::wait_for(area, callback)) { callback(); }
    0
}
