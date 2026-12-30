use core::ptr::read_volatile;
use input::ModePosition;
use settings_table::{PropertyId, StoredCode};
use ui_commit::Display;
use ui_panel::Panel;
use ui_screens::{BatteryFlags, Lever, LiveExposure, NotKept};
use ui_session::{Body, Request, Screens, StockCode, StockScreen};

use crate::{application, message::wake_application};

/// Stock's record of the exposure and the counts, which its record task keeps.
const LIVE: u32 = 0x0094_32a0;
/// The code of the mode dial's position, as stock's application task took it.
const DIAL: u32 = 0x0095_0424;
/// The number of the screen that stock's interface task drew last.
const STOCK_SCREEN: u32 = 0x015e_4b44;

unsafe extern "C" {
    fn xm1_stock_property(property: u32, record: u32) -> u32;
    /// Whether a row of stock's input table is on.
    fn xm1_stock_input_is_on(code: u32) -> bool;
    fn xm1_stock_battery(flags: *mut u32);
    fn xm1_stock_schedule_frame(slot: u32, completion: u32) -> i32;
}

pub struct Xm1 {
    panel: Panel,
}

impl Xm1 {
    /// # Safety
    /// The interface's task holds the only one.
    pub const unsafe fn new() -> Self {
        Self { panel: Panel::new() }
    }
}

/// # Safety
/// `address` is a `T` that stock keeps for as long as it runs.
unsafe fn stock<T: Copy>(address: u32) -> T {
    read_volatile(address as *const T)
}

impl Body for Xm1 {
    fn display(&mut self) -> &mut impl Display {
        &mut self.panel
    }
    fn is_ready(&self) -> bool {
        self.panel.is_ready()
    }
    fn stock_screen(&self) -> StockScreen {
        match unsafe { stock::<u16>(STOCK_SCREEN) } {
            2 => StockScreen::Shooting,
            // While the camera focuses, and with its result.
            4 | 39 => StockScreen::HalfPressed,
            _ => StockScreen::Other,
        }
    }
    fn mode(&self) -> Option<ModePosition> {
        StockCode(unsafe { stock(DIAL) }).mode()
    }
    fn property(&self, property: PropertyId) -> StoredCode {
        StoredCode(unsafe { xm1_stock_property(property.0.into(), 0) } as u16)
    }
    fn live(&self) -> LiveExposure {
        const LENS_PRESENT: u32 = 0x38;
        const FLASH_RAISED: u32 = 0x1c;
        const FIXED_ISO: u32 = 0x0095_68b4;
        unsafe {
            LiveExposure {
                shutter: stock(LIVE + 0xf4),
                aperture: if xm1_stock_input_is_on(LENS_PRESENT) { stock(LIVE + 0x106) } else { 0 },
                deviation: stock(LIVE + 0x108),
                sensitivity: stock(LIVE + 0x168),
                fixed_iso: stock(FIXED_ISO),
                flash: if xm1_stock_input_is_on(FLASH_RAISED) { Lever::Raised } else { Lever::Lowered },
            }
        }
    }
    fn frames_left(&self, word: usize) -> u32 {
        unsafe { stock(LIVE + 4 * word as u32) }
    }
    fn battery(&self) -> BatteryFlags {
        let mut flags = 0;
        unsafe { xm1_stock_battery(&mut flags) };
        BatteryFlags(flags)
    }
    fn not_kept(&self) -> Option<NotKept> {
        /// The settings store's word. Without the store nothing is kept, and Wi-Fi code or a trap word stands there.
        const KEPT: u32 = 0x012f_8000;
        NotKept::from_word(unsafe { stock(KEPT) })
    }
    fn request(&mut self, request: Request) {
        application::REQUESTS.push(request.words());
        wake_application();
    }
    fn set_screens(&mut self, screens: Screens) {
        application::set_screens(screens);
    }
    fn switch_focus_rectangle(&mut self, on: bool) {
        self.panel.switch_focus_rectangle(on);
    }
    fn draw_stock(&mut self) {
        const OWNED_SLOT: u32 = 3;
        unsafe { xm1_stock_schedule_frame(OWNED_SLOT, 0) };
    }
}
