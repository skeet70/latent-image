//! The interface's part of stock's application task: which controls stock gets, and the changes of settings.

use core::sync::atomic::{AtomicU32, Ordering};
use input::Tick;
use settings_table::{focus_area_size, StoredCode};
use ui_screens::{Change, FocusArea};
use ui_session::{Gate, Request, Ring, Screens, StockCode};

use crate::message::{wake_interface, CHANGED};

/// A stock code and its tick, to the interface's task.
pub static EVENTS: Ring<32> = Ring::new();
/// `Request::words`, from the interface's task.
pub static REQUESTS: Ring<16> = Ring::new();

static SCREENS: AtomicU32 = AtomicU32::new(0);
/// Commits whose code stock's table does not have, for the memory reader.
static REFUSED_COMMITS: AtomicU32 = AtomicU32::new(0);

pub fn set_screens(screens: Screens) {
    SCREENS.store(u32::from(screens.up) | u32::from(screens.shoots) << 1, Ordering::Relaxed);
}
fn screens() -> Screens {
    let bits = SCREENS.load(Ordering::Relaxed);
    Screens { up: bits & 1 != 0, shoots: bits & 2 != 0 }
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
    fn xm1_stock_set_property(property: u32, code: u32, record: u32);
    /// Column 0 is the row's number in the property's table, 1 the stored code and 3 the live value.
    fn xm1_stock_convert(property: u32, value: u32, from_column: u32, to_column: u32) -> u32;
    static xm1_stock_convert_failed: AtomicU32;
    fn xm1_stock_commit(property: u32, row: u32);
    fn xm1_stock_set_focus_column(from_centre: i32);
    fn xm1_stock_set_focus_row(from_centre: i32);
    fn xm1_stock_set_focus_size(size: u32);
}

fn commit(change: Change) {
    let (property, code) = (u32::from(change.property.0), u32::from(change.code.0));
    // SAFETY: stock's menus make these calls in this task.
    unsafe {
        let row = xm1_stock_convert(property, code, 1, 0);
        if xm1_stock_convert_failed.load(Ordering::Relaxed) == 0 {
            xm1_stock_commit(property, row);
        } else {
            REFUSED_COMMITS.store(REFUSED_COMMITS.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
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
    }
}

struct Application {
    gate: Gate,
    /// Codes stock is to get as if a control had posted them, each as often as it says.
    due: [(StockCode, u8); 2],
}

static mut APPLICATION: Application = Application { gate: Gate::new(), due: [(StockCode(0), 0); 2] };

impl Application {
    /// Carries out the interface's requests up to the next code for stock.
    fn next_code(&mut self) -> Option<StockCode> {
        loop {
            if let Some((code, times)) = self.due.iter_mut().find(|(_, times)| *times > 0) {
                *times -= 1;
                return Some(*code);
            }
            match Request::from_words(REQUESTS.pop()?)? {
                Request::Commit(change) => commit(change),
                Request::SetFocusArea(area) => set_focus_area(area),
                Request::Turn { dial, direction, steps } => self.due[0] = (StockCode::step(dial, direction), steps.get()),
                Request::OpenPlayback => self.due = [(StockCode::PLAY_PRESSED, 1), (StockCode::PLAY_RELEASED, 1)],
                Request::OpenMenu => self.due = [(StockCode::MENU_PRESSED, 1), (StockCode::MENU_RELEASED, 1)],
            }
        }
    }
}

/// Stock's receive in the application task's loop.
///
/// # Safety
/// The application task calls it with its own request.
#[no_mangle]
unsafe extern "C" fn xm1_ui_application_receive(request: *const ReceiveRequest) -> i32 {
    /// Any failure sends stock's loop round again.
    const TAKEN: i32 = -1;
    let application = &mut *(&raw mut APPLICATION);
    let words = &*request;
    if let Some(StockCode(code)) = application.next_code() {
        *words.code = code;
        *words.argument = 0;
        *words.more = [0; 17];
        return 0;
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
