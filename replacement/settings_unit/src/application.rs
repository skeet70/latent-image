//! The unit's part of stock's application task: its receive, and what it calls to change a setting.

use xm1_settings_keeper::{Body, Custom, Keeper};
use xm1_settings_table::{PropertyId, SETTINGS};

use crate::bank;
use crate::camera::Camera;
use crate::message::{look_after_change, LOOK, WAKE};
use crate::DESK;

const APPLICATION_TASK: u32 = 1;

/// Stock's codes in this task.
const HALF_PRESSED: u32 = 0x07;
const HALF_RELEASED: u32 = 0x87;
const CARD_PIN: u32 = 0x11;
const SWITCHED_ON: u32 = 0x06;
const SWITCHED_OFF: u32 = 0x86;
/// Auto power-off's time is up. A screen may refuse to switch off.
const IDLE_TOO_LONG: u32 = 0xa02;

/// What stock's loop gives its receive.
#[repr(C)]
pub struct ReceiveRequest {
    mode: u32,
    code: *mut u32,
    argument: *mut u32,
    more: *mut [u32; 17],
}

unsafe extern "C" {
    static xm1_settings_parent_receive: unsafe extern "C" fn(*const ReceiveRequest) -> i32;
    fn file_service_current_task() -> u32;
    fn xm1_stock_set_outer(property: u32, code: u32, copy: u32) -> u32;
    fn xm1_stock_commit(property: u32, row: u32);
    fn xm1_stock_reset(property: u32, row: u32);
    fn xm1_stock_restore_named(copy: u32);
    fn xm1_stock_restore_previous();
    fn xm1_settings_after_request();
    static mut xm1_settings_to_set_outer: unsafe extern "C" fn(u32, u32, u32) -> u32;
    static mut xm1_settings_to_restore_named: unsafe extern "C" fn(u32);
    static mut xm1_settings_to_restore_previous: unsafe extern "C" fn();
    static mut xm1_settings_to_idle: unsafe extern "C" fn();
}

/// From here on stock's calls reach the unit.
unsafe fn switch_on() {
    (&raw mut xm1_settings_to_set_outer).write_volatile(set);
    (&raw mut xm1_settings_to_restore_named).write_volatile(restore_named);
    (&raw mut xm1_settings_to_restore_previous).write_volatile(restore_previous);
    (&raw mut xm1_settings_to_idle).write_volatile(xm1_settings_after_request);
}

struct Application {
    keeper: Keeper<{ SETTINGS_ROWS }>,
    started: bool,
    /// The owner is changing something: what the setter is given is kept.
    owner: bool,
}

const SETTINGS_ROWS: usize = SETTINGS.len();

static mut APPLICATION: Application = Application { keeper: Keeper::new(&SETTINGS), started: false, owner: false };

/// # Safety
/// Only the application task calls this, and it holds none across a call that can come back here.
unsafe fn application() -> &'static mut Application {
    &mut *(&raw mut APPLICATION)
}

/// Runs `change`, whose setters the owner has asked for.
unsafe fn for_owner<T>(change: impl FnOnce() -> T) -> T {
    let before = core::mem::replace(&mut application().owner, true);
    let result = change();
    application().owner = before;
    result
}

/// The application loop's receive, once the unit's place is open.
#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_settings_receive(request: *const ReceiveRequest) -> i32 {
    let this = application();
    if !this.started {
        this.started = true;
        switch_on();
        this.keeper.start(&DESK, &mut Camera);
    }
    // Stock's loop would start auto power-off's time again after each message of ours.
    loop {
        let this = application();
        if WAKE.take() || this.keeper.has_news(&Camera) {
            this.keeper.step(&DESK, &mut Camera);
        }
        // The interface changes settings in its receive.
        let result = for_owner(|| xm1_settings_parent_receive(request));
        if result != 0 {
            return result;
        }
        if *(*request).code != LOOK {
            break;
        }
        bank::refuse_unknown();
        application().keeper.step(&DESK, &mut Camera);
    }
    let this = application();
    match *(*request).code {
        HALF_PRESSED => DESK.half_pressed(true),
        HALF_RELEASED => DESK.half_pressed(false),
        CARD_PIN => {
            DESK.card_moved();
            look_after_change();
        }
        // Stock switches off once this task has the code.
        SWITCHED_OFF => {
            this.keeper.write_now(&DESK, &mut Camera);
            DESK.closing(true);
        }
        IDLE_TOO_LONG => this.keeper.write_now(&DESK, &mut Camera),
        SWITCHED_ON => DESK.closing(false),
        _ => {}
    }
    0
}

/// In place of the setter's body. Any task comes here.
unsafe extern "C" fn set(property: u32, code: u32, copy: u32) -> u32 {
    let notes = file_service_current_task() == APPLICATION_TASK && copy == 0 && application().owner && !Camera.in_temporary_session();
    if !notes {
        return xm1_stock_set_outer(property, code, copy);
    }
    let id = PropertyId(property as u16);
    let before = Camera.ordinary(id);
    let result = xm1_stock_set_outer(property, code, copy);
    // Nobody sets anything in a camera that switches off.
    DESK.closing(false);
    let this = application();
    this.keeper.set(&Camera, id, before, Camera.at_custom());
    look_after_change();
    result
}

/// In place of the menus' calls of stock's commit.
#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_settings_commit(property: u32, row: u32) {
    for_owner(|| xm1_stock_commit(property, row));
}

/// In place of the reset screen's call.
#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_settings_reset(property: u32, row: u32) {
    for_owner(|| xm1_stock_reset(property, row));
}

unsafe fn restored() {
    if file_service_current_task() == APPLICATION_TASK && !Camera.in_temporary_session() {
        let this = application();
        this.keeper.restored(&Camera);
        look_after_change();
    }
}

/// Makes the named copy (0) or restores the record from it (1).
unsafe extern "C" fn restore_named(copy: u32) {
    xm1_stock_restore_named(copy);
    if copy == 1 {
        restored();
    }
}

/// Restores the record from its previous values.
unsafe extern "C" fn restore_previous() {
    xm1_stock_restore_previous();
    restored();
}
