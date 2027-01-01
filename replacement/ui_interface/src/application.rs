//! The interface's part of stock's application task: which controls stock gets, and the changes of settings.

use core::sync::atomic::{AtomicI8, AtomicU32, AtomicU8, Ordering};
use input::Tick;
use settings_table::{flash_mode, focus_area_size, image_size, sunlight_mode, PropertyId, StoredCode, SETTINGS};
use ui_screens::{Aspect, BankAction, Change, Corner, DateTime, EntryName, FocusArea, ImageSize, Stored};
use ui_session::{Gate, Request, Ring, Screens, StockCode};

use crate::bank;
use crate::player::Teller;
use crate::message::{wake_interface, CHANGED};

/// A stock code and its tick, to the interface's task.
pub static EVENTS: Ring<32> = Ring::new();
/// `Request::words`, from the interface's task.
pub static REQUESTS: Ring<16> = Ring::new();

static SCREENS: AtomicU32 = AtomicU32::new(0);
static RECEIVING: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

pub fn receiving() -> bool {
    RECEIVING.load(Ordering::Acquire)
}
/// Changes stock did not allow and codes its table does not have, for the memory reader.
static REFUSED: AtomicU32 = AtomicU32::new(0);

pub fn set_screens(screens: Screens) {
    SCREENS.store(screens.word(), Ordering::Relaxed);
}
fn screens() -> Screens {
    Screens::from_word(SCREENS.load(Ordering::Relaxed))
}

/// What stock's loop gives its receive.
#[repr(C)]
pub struct ReceiveRequest {
    mode: u32,
    code: *mut u32,
    argument: *mut u32,
    more: *mut [u32; 17],
}

unsafe extern "C" {
    fn xm1_parent_application_receive(request: *const ReceiveRequest) -> i32;
    fn xm1_stock_property(property: u32, record: u32) -> u32;
    fn xm1_stock_set_property(property: u32, code: u32, record: u32);
    /// Gives the lens on the adapter's focal length to the camera.
    fn xm1_stock_use_focal_length();
    /// Column 0 is the row's number in the property's table, 1 the stored code and 3 the live value.
    fn xm1_stock_convert(property: u32, value: u32, from_column: u32, to_column: u32) -> u32;
    static xm1_stock_convert_failed: AtomicU32;
    fn xm1_stock_commit(property: u32, row: u32);
    /// Changes the setting to its other value and live view's record with it, which `xm1_stock_commit` leaves out for
    /// this one.
    fn xm1_stock_toggle_sunlight();
    /// Sends live view its record if that differs from the last one sent.
    fn xm1_stock_send_live_record();
    /// Copies the live cells to the task that takes the pictures. A photo has the values last published.
    fn xm1_stock_publish_settings() -> i32;
    /// Not 0 from a publication to its answer `0x837`, which only the receive at the start of a round of stock's loop
    /// takes as the end.
    static xm1_stock_holds_keys: AtomicU8;
    /// Fills the cells from which the setters below take their value.
    fn xm1_stock_set_event(event: u32, value: u32, second: u32, third: u32, trigger: u32);
    fn xm1_stock_may_set_shutter(trigger: u32) -> u32;
    fn xm1_stock_set_shutter();
    fn xm1_stock_may_step_aperture(trigger: u32) -> bool;
    fn xm1_stock_step_aperture();
    fn xm1_stock_may_shift_program(trigger: u32) -> bool;
    fn xm1_stock_shift_program();
    /// The aperture in use and the last and the first in the lens's list.
    static xm1_stock_aperture: AtomicU8;
    static xm1_stock_aperture_last: AtomicU8;
    static xm1_stock_aperture_first: AtomicU8;
    static xm1_stock_program_shift: AtomicI8;
    /// The date and the time that the call below gives the clock, and that stock's own menu fills.
    static mut xm1_stock_menu_date: MenuDate;
    static mut xm1_stock_menu_time: [u8; 2];
    fn xm1_stock_set_clock();
    fn xm1_stock_set_focus_column(from_centre: i32);
    fn xm1_stock_set_focus_row(from_centre: i32);
    fn xm1_stock_set_focus_size(size: u32);
}

fn commit(change: Change) {
    if change.property == sunlight_mode::ID {
        // SAFETY: stock's held Q makes these calls in this task.
        unsafe {
            if xm1_stock_property(change.property.0.into(), 0) != u32::from(change.code.0) {
                xm1_stock_toggle_sunlight();
                xm1_stock_send_live_record();
            }
        }
        return;
    }
    /// AUTO and SR+ keep a flash mode of their own.
    const AUTOMATIC_FLASH: [PropertyId; 2] = [PropertyId(0x1ef), PropertyId(0x209)];
    /// Stock's menu commits each digit under a number of its own, from this one on.
    const FOCAL_LENGTH: PropertyId = PropertyId(0x58);
    const SHADED_CORNER: PropertyId = PropertyId(0x68);
    let menu = if AUTOMATIC_FLASH.contains(&change.property) { Some(&flash_mode::SETTING) } else { SETTINGS.get(change.property) };
    let Some(property) = menu.and_then(|setting| setting.commit) else { return count_refusal() };
    let code = u32::from(change.code.0);
    if property == FOCAL_LENGTH {
        // SAFETY: stock's menu ends with these calls in this task, after one for each digit.
        unsafe {
            xm1_stock_set_property(change.property.0.into(), code, 0);
            xm1_stock_use_focal_length();
            xm1_stock_publish_settings();
        }
        return;
    }
    if let Some(corner) = Corner::of(change.property) {
        // SAFETY: stock's menu sets the corner in this task before it commits a shading.
        unsafe { xm1_stock_set_property(SHADED_CORNER.0.into(), xm1_stock_convert(SHADED_CORNER.0.into(), corner as u32, 0, 1), 0) };
    }
    // SAFETY: stock's menus make these calls in this task.
    unsafe {
        let row = xm1_stock_convert(property.0.into(), code, 1, 0);
        if xm1_stock_convert_failed.load(Ordering::Relaxed) == 0 {
            xm1_stock_commit(property.0.into(), row);
            xm1_stock_publish_settings();
        } else {
            count_refusal();
        }
    }
}

fn set_picture_shape(size: ImageSize, aspect: Aspect) {
    /// Stock's table `0x7a00cc` holds four aspects for each size, and the first is not in its menu.
    const ASPECTS: u32 = 4;
    let row = u32::from(size.code().0) * ASPECTS + u32::from(aspect.code().0);
    // SAFETY: stock's menu makes these calls in this task.
    unsafe {
        xm1_stock_commit(image_size::ID.0.into(), row);
        xm1_stock_publish_settings();
    }
}

pub fn count_refusal() {
    REFUSED.store(REFUSED.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
}

/// The numbers and triggers of stock's live view events. Up and down are the triggers' own directions.
mod event {
    pub const SHUTTER: u32 = 0x97;
    pub const PROGRAM_SHIFT: u32 = 0x99;
    pub const APERTURE: u32 = 0x9a;
    pub const VALUE_SET: u32 = 0x80;
    pub const UP: u32 = 0x21;
    pub const DOWN: u32 = 0x22;
    pub const APERTURE_UP: u32 = 0x47;
    pub const APERTURE_DOWN: u32 = 0x48;
}

fn set_shutter(StoredCode(code): StoredCode) {
    /// Stock's live scale begins at 13 for 30 seconds, whose stored code is 1.
    const LIVE_FROM_CODE: u32 = 12;
    // SAFETY: stock's live view makes these calls in this task.
    unsafe {
        if xm1_stock_may_set_shutter(event::VALUE_SET) == 0 {
            return count_refusal();
        }
        xm1_stock_set_event(event::SHUTTER, u32::from(code) + LIVE_FROM_CODE, 0, 0, 0);
        xm1_stock_set_shutter();
    }
}

fn step_aperture(steps: i8) {
    let trigger = if steps > 0 { event::APERTURE_UP } else { event::APERTURE_DOWN };
    // SAFETY: stock's live view makes these calls in this task.
    unsafe {
        if !xm1_stock_may_step_aperture(trigger) {
            return count_refusal();
        }
        let position = |cell: &AtomicU8| i32::from(cell.load(Ordering::Relaxed));
        let now = position(&xm1_stock_aperture);
        let steps = i32::from(steps).min(position(&xm1_stock_aperture_last) - now).max(position(&xm1_stock_aperture_first) - now);
        xm1_stock_set_event(event::APERTURE, 0, steps as u32, 0, trigger);
        xm1_stock_step_aperture();
    }
}

fn shift_program(steps: i8) {
    let (trigger, step) = if steps > 0 { (event::UP, 1) } else { (event::DOWN, -1) };
    for _ in 0..steps.unsigned_abs() {
        // SAFETY: stock's live view makes these calls in this task.
        unsafe {
            if !xm1_stock_may_shift_program(trigger) {
                return count_refusal();
            }
            let next = i32::from(xm1_stock_program_shift.load(Ordering::Relaxed)) + step;
            xm1_stock_set_event(event::PROGRAM_SHIFT, next as u32, 0, 0, 0);
            xm1_stock_shift_program();
        }
    }
}

fn set_focus_area(area: FocusArea) {
    let from_centre = |StoredCode(cell): StoredCode| i32::from(cell) - i32::from(FocusArea::CELLS / 2);
    let [column, row, size] = area.stored();
    // SAFETY: stock's focus area screen makes these calls in this task.
    unsafe {
        for change in [column, row, size] {
            xm1_stock_set_property(change.property.0.into(), change.code.0.into(), 0);
        }
        xm1_stock_set_focus_column(from_centre(column.code));
        xm1_stock_set_focus_row(from_centre(row.code));
        xm1_stock_set_focus_size(xm1_stock_convert(focus_area_size::ID.0.into(), size.code.0.into(), 1, 3));
        xm1_stock_publish_settings();
    }
}

#[repr(C)]
struct MenuDate {
    year: u16,
    month: u8,
    day: u8,
}

fn set_clock(time: DateTime) {
    let [year, month, day, hour, minute, _] = time.fields();
    // SAFETY: stock's menu fills the two cells and makes this call in this task.
    unsafe {
        (&raw mut xm1_stock_menu_date).write_volatile(MenuDate { year: 2000 + u16::from(year), month, day });
        (&raw mut xm1_stock_menu_time).write_volatile([hour, minute]);
        xm1_stock_set_clock();
    }
}

fn holds_keys() -> bool {
    // SAFETY: a byte that stock changes in this task.
    unsafe { xm1_stock_holds_keys.load(Ordering::Relaxed) != 0 }
}

struct Application {
    gate: Gate,
    /// Codes stock is to get as if a key had posted them.
    due: [Option<StockCode>; 2],
    player: Teller,
    /// For the next save at C.
    name: EntryName,
}

static mut APPLICATION: Application = Application { gate: Gate::new(), due: [None; 2], player: Teller::new(), name: EntryName::BLANK };

impl Application {
    /// Carries out the interface's requests up to the next code for stock.
    fn next_code(&mut self) -> Option<StockCode> {
        loop {
            if holds_keys() {
                return None;
            }
            if let Some(code) = self.due.iter_mut().find_map(Option::take) {
                return Some(code);
            }
            match Request::from_words(REQUESTS.pop()?)? {
                Request::Commit(change) => commit(change),
                Request::SetFocusArea(area) => set_focus_area(area),
                Request::SetPictureShape(size, aspect) => set_picture_shape(size, aspect),
                Request::SetShutter(code) => set_shutter(code),
                Request::StepAperture(steps) => step_aperture(steps),
                Request::ShiftProgram(steps) => shift_program(steps),
                Request::SetClock(time) => set_clock(time),
                Request::Player(command) => self.player.tell(command),
                Request::UseEntry(slot) => bank::ask(bank::Verb::Use, slot),
                Request::NameEntry(part) => self.name = self.name.with(part),
                Request::ChangeBank(slot, BankAction::Save) => bank::save(slot, self.name),
                Request::ChangeBank(slot, BankAction::MakeDefault) => bank::ask(bank::Verb::MakeDefault, slot),
                Request::ChangeBank(slot, BankAction::Clear) => bank::ask(bank::Verb::Clear, slot),
                Request::KeepSettings => bank::keep_settings(),
                Request::OpenPlayback => self.due = [Some(StockCode::PLAY_PRESSED), Some(StockCode::PLAY_RELEASED)],
                Request::OpenWhiteBalances => self.due = [Some(StockCode::RIGHT_PRESSED), Some(StockCode::RIGHT_RELEASED)],
                Request::PushSubDial => self.due = [Some(StockCode::SUB_DIAL_PUSHED), Some(StockCode::SUB_DIAL_RELEASED)],
                Request::OpenMenu | Request::PressOk => self.due = [Some(StockCode::MENU_PRESSED), Some(StockCode::MENU_RELEASED)],
            }
        }
    }
}

/// Stock's receive in the application task's loop.
///
/// # Safety
/// The application task calls it with its own request.
#[no_mangle]
pub unsafe extern "C" fn xm1_ui_application_receive(request: *const ReceiveRequest) -> i32 {
    /// Any failure sends stock's loop round again.
    const TAKEN: i32 = -1;
    if !RECEIVING.load(Ordering::Relaxed) {
        RECEIVING.store(true, Ordering::Release);
        wake_interface();
    }
    let application = &mut *(&raw mut APPLICATION);
    let words = &*request;
    if !holds_keys() {
        if let Some(StockCode(code)) = application.next_code() {
            *words.code = code;
            *words.argument = 0;
            *words.more = [0; 17];
            return 0;
        }
        if holds_keys() {
            return TAKEN;
        }
    }
    let result = xm1_parent_application_receive(request);
    if result != 0 {
        return result;
    }
    let code = *words.code;
    if code == u32::from(CHANGED) {
        return TAKEN;
    }
    let Some(input) = StockCode(code).input() else { return 0 };
    let route = application.gate.route(input, screens());
    if route.interface {
        let Tick(at) = ui_panel::now();
        EVENTS.push([code, at]);
        wake_interface();
    }
    if route.stock { 0 } else { TAKEN }
}
