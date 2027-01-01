use core::ptr::read_volatile;
use input::ModePosition;
use settings_table::{shoot_without_lens, PropertyId, StoredCode};
use ui_commit::Display;
use ui_panel::Panel;
use ui_screens::{Bank, BatteryFlags, CardStop, DateTime, DistanceMarks, Fault, Lever, LiveExposure, NextShot, FileReport, Losses, PictureReport, NotKept, Playing, RestartReason, SecondsLeft, SequenceStop, Warnings, WhiteBalanceStep};
use ui_session::{Body, Request, Screens, StockCode, StockScreen};

use crate::{application, bank, player, message::wake_application, shared::Latest};

/// Stock's record of the exposure and the counts, which its record task keeps.
const LIVE: u32 = 0x0094_32a0;
/// The code of the mode dial's position, as stock's application task took it.
const DIAL: u32 = 0x0095_0424;
/// The number of the screen that stock's interface task drew last.
const STOCK_SCREEN: u32 = 0x015e_4b44;
/// The self-timer's seconds, which stock's application task counts down.
const TIMER: u32 = 0x0095_1530;
const SCENE: u32 = 0x0091_68dc;
/// A row of stock's input table.
const LENS_PRESENT: u32 = 0x38;
/// 0 while stock speaks with no lens.
const LENS_WATCH: u32 = 0x96_aff4;

fn has_lens() -> bool {
    // The input alone stays on after the lens is taken off.
    unsafe { xm1_stock_input_is_on(LENS_PRESENT) && stock::<u32>(LENS_WATCH) != 0 }
}

unsafe extern "C" {
    fn xm1_stock_property(property: u32, record: u32) -> u32;
    /// Whether a row of stock's input table is on.
    fn xm1_stock_input_is_on(code: u32) -> bool;
    fn xm1_stock_battery(flags: *mut u32);
    /// Year since 2000, month, day, hour, minute and second.
    fn xm1_stock_clock(fields: *mut [u8; 6]);
    fn xm1_stock_schedule_frame(slot: u32, completion: u32) -> i32;
    static xm1_ui_takes_pictures: u32;
}

pub struct Xm1 {
    panel: Panel,
    bank: Latest<Bank>,
    playing: Latest<Playing>,
}

impl Xm1 {
    /// # Safety
    /// The interface's task holds the only one.
    pub const unsafe fn new() -> Self {
        Self { panel: Panel::new(), bank: Latest::new(), playing: Latest::new() }
    }
}

/// # Safety
/// `address` is a `T` that stock keeps for as long as it runs.
unsafe fn stock<T: Copy>(address: u32) -> T {
    read_volatile(address as *const T)
}

fn sequence_stop() -> SequenceStop {
    /// The picture sequence's word, through the uncached alias.
    const SEQUENCE_STOP: u32 = 0x40f9_c720;
    SequenceStop(unsafe { stock(SEQUENCE_STOP) })
}

fn warnings() -> Warnings {
    const WARNINGS: u32 = 0x0095_0118;
    let [low, high]: [u32; 2] = unsafe { stock(WARNINGS) };
    Warnings(u64::from(high) << 32 | u64::from(low))
}

impl Body for Xm1 {
    fn display(&mut self) -> &mut impl Display {
        &mut self.panel
    }
    fn is_ready(&self) -> bool {
        application::receiving() && self.panel.is_ready()
    }
    fn stock_screen(&self) -> StockScreen {
        match unsafe { stock::<u16>(STOCK_SCREEN) } {
            // 3 is the card with the mode's name, over live view.
            2 | 3 => StockScreen::Shooting,
            1 | 331 => StockScreen::Changing,
            334 => StockScreen::Waiting,
            336 => StockScreen::Storing,
            43 => StockScreen::Magnified,
            // While the camera focuses, and with its result.
            4 => StockScreen::Focusing,
            39 => StockScreen::HalfPressed,
            // Stock counts one more than it draws.
            // A photo, one that is loading, the information, pages of small pictures and a magnified one.
            100..=139 => StockScreen::Playback,
            54 => StockScreen::WhiteBalances,
            55 => StockScreen::WhiteBalance(WhiteBalanceStep::Aiming),
            56 => StockScreen::WhiteBalance(WhiteBalanceStep::Measured),
            34 => StockScreen::Countdown(SecondsLeft(unsafe { stock::<u8>(TIMER) }.saturating_sub(1))),
            _ => StockScreen::Other,
        }
    }
    fn mode(&self) -> Option<ModePosition> {
        StockCode(unsafe { stock(DIAL) }).mode()
    }
    fn property(&self, property: PropertyId) -> StoredCode {
        StoredCode(unsafe { xm1_stock_property(property.0.into(), 0) } as u16)
    }
    fn clock(&self) -> Option<DateTime> {
        let mut fields = [0; 6];
        unsafe { xm1_stock_clock(&mut fields) };
        let [year, month, day, hour, minute, second] = fields;
        DateTime::new(year, month, day, hour, minute, second)
    }
    fn live(&self) -> LiveExposure {
        const FLASH_RAISED: u32 = 0x1c;
        const FIXED_ISO: u32 = 0x0095_68b4;
        const FILM: u32 = 0x0095_68b8;
        unsafe {
            LiveExposure {
                shutter: stock(LIVE + 0xf4),
                aperture: if has_lens() { stock(LIVE + 0x106) } else { 0 },
                deviation: stock(LIVE + 0x108),
                sensitivity: stock(LIVE + 0x168),
                fixed_iso: stock(FIXED_ISO),
                film: stock(FILM),
                scene: stock(SCENE),
                flash: if xm1_stock_input_is_on(FLASH_RAISED) { Lever::Raised } else { Lever::Lowered },
            }
        }
    }
    fn bank(&self) -> Option<Bank> {
        self.bank.after(bank::read())
    }
    fn playing(&self) -> Option<Playing> {
        self.playing.after(player::read())
    }
    fn distance(&self) -> Option<DistanceMarks> {
        /// Where stock keeps the address of its live view's record.
        const RECORD: u32 = 0x0097_2f38;
        /// The focused distance and the ends of the sharp range follow each other.
        const MARKS: u32 = 0x990;
        const FLAGS: u32 = 0x126;
        /// The lens is being asked, and stock keeps the marks it drew.
        const STALE: u16 = 0x800;
        /// Stock draws the bar without marks.
        const WITHOUT: u32 = 3;
        let record: u32 = unsafe { stock(RECORD) };
        if record == 0 || unsafe { stock::<u16>(record + FLAGS) } & STALE != 0 || unsafe { stock::<u32>(record) } & WITHOUT != 0 {
            return None;
        }
        let [focused, nearest, farthest] = unsafe { stock::<[u32; 3]>(record + MARKS) };
        DistanceMarks::new(focused, nearest, farthest)
    }
    fn frames_left(&self, word: usize) -> u32 {
        unsafe { stock(LIVE + 4 * word as u32) }
    }
    fn battery(&self) -> BatteryFlags {
        let mut flags = 0;
        unsafe { xm1_stock_battery(&mut flags) };
        BatteryFlags(flags)
    }
    fn failed_white_balance(&self) -> Option<WhiteBalanceStep> {
        warnings().white_balance()
    }
    fn not_kept(&self) -> Option<NotKept> {
        /// The settings store's word. Without the store nothing is kept, and Wi-Fi code or a trap word stands there.
        const KEPT: u32 = 0x012f_8000;
        NotKept::from_word(unsafe { stock(KEPT) })
    }
    fn restart_needed(&self) -> Option<RestartReason> {
        sequence_stop().restart()
    }
    fn fault(&self) -> Option<Fault> {
        let no_lens = || {
            let needs_one = self.property(shoot_without_lens::ID) == shoot_without_lens::OFF;
            (needs_one && !has_lens()).then_some(Fault::NoLens)
        };
        /// `picture_card_stop` of the card writer.
        const CARD_STOP: u32 = 0x00f2_57a0;
        sequence_stop().fault()
            .or_else(|| CardStop(unsafe { stock(CARD_STOP) }).fault())
            .or_else(|| warnings().fault())
            .or_else(no_lens)
    }
    fn refused_to_keep(&self) -> bool {
        bank::refused()
    }
    fn takes_pictures(&self) -> bool {
        // SAFETY: the stage changes the word in the image, where the compiler does not see it.
        unsafe { read_volatile(&raw const xm1_ui_takes_pictures) != 0 }
    }
    fn next_shot(&self) -> NextShot {
        const NEXT_SHOT: u32 = 0x00bf_19a8;
        NextShot(unsafe { stock(NEXT_SHOT) })
    }
    fn has_unsaved_pictures(&self) -> bool {
        /// The picture sequence's count. Its units before v22 have none, and other images have code there.
        const UNSAVED: u32 = 0x40f9_c730;
        const MOST: u32 = 255;
        self.is_saving() || (1..=MOST).contains(&unsafe { stock::<u32>(UNSAVED) })
    }
    fn is_saving(&self) -> bool {
        /// The picture sequence's word. Other images have code there.
        const SAVING: u32 = 0x40f9_c728;
        unsafe { stock::<u32>(SAVING) == 1 }
    }
    fn losses(&self) -> Option<Losses> {
        /// Development's words about the last incomplete picture. The last is written last.
        const PICTURE_INCOMPLETE: u32 = 0x0139_ff04;
        /// `picture_lost` of the card writer, which writes the first word last.
        const PICTURE_LOST: u32 = 0x00f2_57a4;
        let [count, file, state, again] = [8, 0, 4, 8].map(|offset| unsafe { stock(PICTURE_INCOMPLETE + offset) });
        let report = PictureReport([file, state, count]);
        if report.is_kept() || again != count {
            return report.losses().filter(|_| again == count);
        }
        let [files, folder, number, reason, again] = [0, 4, 8, 12, 0].map(|offset| unsafe { stock(PICTURE_LOST + offset) });
        FileReport([files, folder, number, reason]).losses().filter(|_| again == files)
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
