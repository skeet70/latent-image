//! The `0x816` arm of the stock presenter `0x00d3d894` (`I5:d3e2e0-d40094`) and the `0x816` path of
//! `0x00d40094` (`I5:d40094-d401c4`).

use crate::menu_engine::halt::{Halt, HaltClass, UnitEntry};

/// A presenter event in `r0`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Event(pub u32);

impl Event {
    pub const REDRAW: Event = Event(0x816);
}

/// The open menu node `0x61d154` returns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Node(pub u32);

const LAST_NODE: u32 = 133;

/// An argument of `0xd38d98`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Screen(pub u16);

/// An argument of `0xd297ac`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Dialog(pub u16);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Word(pub u32);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Byte(pub u32);

const SETTINGS_B0D0: Word = Word(0x0094_f650);
const SETTINGS_B0E4: Word = Word(0x0094_f664);
const SETTINGS_B0EC: Word = Word(0x0094_f66c);
const SETTINGS_BB6C: Word = Word(0x0095_00ec);
const SETTINGS_BB90: Byte = Byte(0x0095_0110);
const SETTINGS_BF28: Word = Word(0x0095_04a8);
const SETTINGS_E4EC: Word = Word(0x0095_2a6c);
const SETTINGS_FD20: Word = Word(0x0095_42a0);
const SETTINGS_FD24: Word = Word(0x0095_42a4);
const SETTINGS_FF88: Word = Word(0x0095_4508);
const SETTINGS_FFA4: Word = Word(0x0095_4524);
const SETTINGS_10774: Word = Word(0x0095_4cf4);
const SETTINGS_1077C: Byte = Byte(0x0095_4cfc);
const UI_0: Word = Word(0x0095_6838);
const UI_FC: Word = Word(0x0095_6934);
const UI_100: Word = Word(0x0095_6938);
const UI_104: Word = Word(0x0095_693c);
const UI_13C: Word = Word(0x0095_6974);
const UI_338: Byte = Byte(0x0095_6b70);
const PRESENT_PENDING: Word = Word(0x0146_7a08);
const PENDING_4: Word = Word(0x0146_7a14);
const SOURCE_STATE: Word = Word(0x0146_7a30);
const SOURCE_SELECT: Word = Word(0x0146_7a54);

pub trait Services {
    fn word(&mut self, cell: Word) -> u32;
    fn byte(&mut self, cell: Byte) -> u8;
    fn set_word(&mut self, cell: Word, value: u32);
    fn set_byte(&mut self, cell: Byte, value: u8);
    /// `0x635944(0)`.
    fn clear_preview(&mut self);
    /// `0x61d154`.
    fn node(&mut self) -> Node;
    /// `0x61d1f4`.
    fn class(&mut self) -> u32;
    /// `0x61d244`.
    fn token(&mut self) -> u32;
    /// `0x6394d0`.
    fn mode_d0(&mut self) -> u32;
    /// `0x61c93c(property, bank)`.
    fn current(&mut self, property: u32, bank: u32) -> u32;
    /// `0xd38d98`.
    fn redraw(&mut self, screen: Screen);
    /// `0xd297ac`.
    fn dialog(&mut self, dialog: Dialog);
    /// `0xd3cdfc(low, high)`.
    fn state_in(&mut self, low: u32, high: u32) -> u32;
    /// `0xd38d28`.
    fn call_d38d28(&mut self, code: u32);
    fn call_d18640(&mut self);
    fn call_d1f0e0(&mut self);
    fn call_d18bc4(&mut self);
    fn call_d15904(&mut self);
    fn call_61d018(&mut self) -> u32;
    fn call_61d1a4(&mut self) -> u32;
    /// `0x63c28c(value)`.
    fn call_63c28c(&mut self, value: u32) -> u32;
    /// `0xd3b198(code, first, second)`.
    fn call_d3b198(&mut self, code: u32, first: u32, second: u32);
}

#[derive(Clone, Copy)]
enum Arm {
    Redraw(u16),
    /// `Redraw` unless `SETTINGS_BB90` is set.
    RedrawIdle(u16),
    /// The first screen when `UI_0` is `0x2c`, else the second.
    RedrawUi(u16, u16),
    Dialog(u16),
    Exit,
    Body(Body),
}

/// A case body, by its stock address.
#[derive(Clone, Copy)]
enum Body {
    E510,
    E558,
    E63c,
    E6f4,
    E7b0,
    E868,
    E968,
    Ea3c,
    Ea74,
    Eb00,
    Ec04,
    Ec78,
    Ecb4,
    Ed08,
    Ed8c,
    Ee60,
    Eeb4,
    Ef54,
    Eff8,
    F0d8,
    F174,
    F198,
    F1d4,
    F310,
    F3fc,
    F4e8,
    F5d0,
    F6c0,
    F7dc,
    F8d8,
    F9c4,
    Fab0,
    Fb9c,
    Fc58,
    Fd0c,
    Fd60,
    Fd80,
    Fdb4,
    Fec4,
}

use Arm::{Body as B, Dialog as D, Exit, Redraw as R, RedrawIdle as I, RedrawUi as U};

/// The stock jump table at `0xd3e2f8`, by node.
const ARMS: [Arm; LAST_NODE as usize + 1] = [
    B(Body::E510), B(Body::E558), B(Body::E63c), R(0x418), Exit, Exit, Exit, R(0x417),
    B(Body::Ea3c), B(Body::Ea74), B(Body::F5d0), B(Body::F7dc), R(0x139), B(Body::F6c0), B(Body::F1d4), B(Body::F4e8),
    B(Body::Fc58), B(Body::F9c4), B(Body::Fab0), B(Body::Fb9c), B(Body::F8d8), B(Body::E6f4), B(Body::E7b0), B(Body::E868),
    B(Body::E968), B(Body::Eb00), I(0x43e), R(0x13a), R(0x439), R(0x40e), R(0x40f), R(0x410),
    R(0x15a), R(0x15b), R(0x15b), R(0x15b), R(0x44d), R(0x13e), B(Body::F310), B(Body::F3fc),
    I(0x43d), R(0x50b), B(Body::Ef54), R(0x406), R(0x408), B(Body::F0d8), B(Body::F174), B(Body::F198),
    B(Body::Fd0c), D(0x323), D(0x415), D(0x40d), D(0x40c), D(0x40b), R(0x438), R(0x438),
    B(Body::Fd80), R(0x386), I(0x440), B(Body::Eff8), R(0x448), R(0x439), R(0x50b), B(Body::Ec04),
    B(Body::Ec78), I(0x431), R(0x411), B(Body::Ed08), B(Body::Ecb4), B(Body::Ecb4), I(0x416), I(0x432),
    B(Body::Ed8c), R(0x438), R(0x43a), R(0x438), R(0x41f), B(Body::Eeb4), R(0x412), R(0x413),
    R(0x414), R(0x44f), R(0x50b), I(0x441), I(0x407), R(0x443), B(Body::Ee60), R(0x446),
    R(0x449), R(0x44b), R(0x50b), B(Body::Fd60), B(Body::Fec4), B(Body::F0d8), B(Body::F198), B(Body::Fdb4),
    U(0x405, 0x404), B(Body::Eb00), R(0x13c), B(Body::E558), B(Body::E558), B(Body::E558), B(Body::E558), B(Body::E558),
    B(Body::E558), B(Body::E558), B(Body::Ea3c), B(Body::E558), B(Body::E558), U(0x402, 0x407), B(Body::E558), R(0x13b),
    B(Body::E558), R(0x50b), R(0x50b), U(0x402, 0x407), B(Body::E558), B(Body::E558), B(Body::E558), B(Body::E558),
    B(Body::E558), R(0x13a), R(0x44e), R(0x442), R(0x44a), R(0x387), R(0x388), I(0x450),
    R(0x161), R(0x162), R(0x50b), R(0x163), R(0x164), R(0x165),
];

fn halt(class: HaltClass, argument: u32) -> Halt {
    Halt { entry: UnitEntry::Presenter, class, argument }
}

/// `0xd3d894(event)` for event `0x816`.
pub fn present<S: Services>(s: &mut S, event: Event) -> Result<(), Halt> {
    if event != Event::REDRAW { return Err(halt(HaltClass::PresenterEvent, event.0)); }
    s.clear_preview();
    let Node(node) = s.node();
    let arm = *ARMS.get(node as usize).ok_or(halt(HaltClass::PresenterNode, node))?;
    match arm {
        Arm::Redraw(screen) => redraw(s, screen),
        Arm::RedrawIdle(screen) => if idle(s) { redraw(s, screen) },
        Arm::RedrawUi(first, second) => { let screen = by_ui(s, first, second); redraw(s, screen) }
        Arm::Dialog(dialog) => s.dialog(Dialog(dialog)),
        Arm::Exit => {}
        Arm::Body(body) => case(s, body),
    }
    s.set_word(PRESENT_PENDING, 0);
    Ok(())
}

/// `0xd40094(event)` for event `0x816`.
pub fn present_d40094<S: Services>(s: &mut S, event: Event) -> Result<(), Halt> {
    if event != Event::REDRAW { return Err(halt(HaltClass::PresenterEvent, event.0)); }
    let code = s.word(SETTINGS_B0E4);
    let state = s.word(SETTINGS_B0EC);
    if s.call_61d018() == 1 {
        if s.call_61d1a4() != 4 { s.call_d18640(); }
    } else if !(s.call_63c28c(29) != 0 && s.word(PENDING_4) == 0xdc) && code != 0x20e {
        s.call_d18640();
    }
    if state == 0xf000 { return present(s, event); }
    if s.call_61d018() == 1 { s.call_d3b198(0xa6d, code, state & 0xffff); }
    if code != 0x13a { return Ok(()); }
    if matches!(s.word(UI_13C), 3..=6) { redraw(s, 0x120) } else { s.call_d15904() }
    Ok(())
}

fn redraw<S: Services>(s: &mut S, screen: u16) { s.redraw(Screen(screen)) }

fn idle<S: Services>(s: &mut S) -> bool { s.byte(SETTINGS_BB90) == 0 }

fn by_ui<S: Services>(s: &mut S, first: u16, second: u16) -> u16 {
    if s.word(UI_0) == 0x2c { first } else { second }
}

/// Of `0xd3cdfc` over four state ranges, then over two.
enum Gate { Clear, Held, Neither }

fn gate<S: Services>(s: &mut S) -> Gate {
    if s.state_in(0xa05, 0xa05) == 0 && s.state_in(7, 8) == 0 && s.state_in(0x302, 0x31d) == 0 && s.state_in(0x205, 0x205) == 0 {
        Gate::Clear
    } else if s.state_in(7, 8) == 1 || s.state_in(0x34, 0x34) == 1 {
        Gate::Held
    } else {
        Gate::Neither
    }
}

/// `other` unless `SETTINGS_B0D0` is 2.
fn gated<S: Services>(s: &mut S, other: impl FnOnce(&mut S), clear: impl FnOnce(&mut S), held: impl FnOnce(&mut S)) {
    if staged(s) { gate_then(s, clear, held) } else { other(s) }
}

fn gate_then<S: Services>(s: &mut S, clear: impl FnOnce(&mut S), held: impl FnOnce(&mut S)) {
    match gate(s) {
        Gate::Clear => clear(s),
        Gate::Held => held(s),
        Gate::Neither => {}
    }
}

fn staged<S: Services>(s: &mut S) -> bool { s.word(SETTINGS_B0D0) == 2 }

fn mark<S: Services>(s: &mut S) {
    if s.word(UI_100) != 0 || s.word(UI_FC) != 2 {
        redraw(s, 0x92e);
        s.set_word(SETTINGS_BF28, 1);
    }
}

fn review<S: Services>(s: &mut S) {
    if matches!(s.word(UI_13C), 3..=6) { s.call_d18bc4() } else { redraw(s, 0x104) }
}

fn finish<S: Services>(s: &mut S) {
    redraw(s, 0x104);
    s.call_d1f0e0();
}

fn ui_redraw<S: Services>(s: &mut S) { let screen = by_ui(s, 0x202, 0x104); redraw(s, screen) }

/// `I5:d3ef54` and `I5:d3f010`.
fn pending<S: Services>(s: &mut S, screen: u16) {
    if s.mode_d0() != 0 {
        let listed = (s.class() == 5 && s.token() == 0x9c) || s.class() == 0x238 || (s.class() == 0x220 && s.token() == 3);
        if listed && staged(s) { return; }
    }
    redraw(s, screen)
}

fn case<S: Services>(s: &mut S, body: Body) {
    let held = |s: &mut S| redraw(s, 0x104);
    match body {
        Body::E510 => {
            let mode = s.word(SETTINGS_BB6C);
            let screen = if mode == 3 { by_ui(s, 0x402, 0x400) } else if mode == 4 { 0x403 } else { 0x407 };
            redraw(s, screen)
        }
        Body::E558 => {
            let screen = if s.word(UI_0) == 0x2c {
                if s.class() == 0xf5 { 0x159 } else { 0x402 }
            } else if s.class() == 0xf5 {
                0x159
            } else if s.word(SETTINGS_FF88) == 1 {
                0x135
            } else {
                0x400
            };
            redraw(s, screen)
        }
        Body::E63c => gated(s, |s| redraw(s, 0x10f), finish, held),
        Body::E6f4 => gated(s, |s| redraw(s, 0x10b), |s| { s.call_d18640(); finish(s) }, held),
        Body::E7b0 => gated(s, |s| redraw(s, 0x10d), finish, held),
        Body::E868 => gated(s, |s| redraw(s, 0x10c), finish, held),
        Body::E968 => {
            let other = s.class() != 0x185;
            s.set_word(SETTINGS_FFA4, other as u32);
            redraw(s, 0x158)
        }
        Body::Ea3c => {
            let screen = if s.class() == 0x12e || s.class() == 0x12f { 0x14b } else { 0x434 };
            redraw(s, screen)
        }
        Body::Ea74 => {
            if s.class() == 0x131 { return redraw(s, 0x148); }
            if s.class() == 0x133 || s.class() == 0x134 || s.class() == 0x135 {
                if s.word(PRESENT_PENDING) != 0 {
                    redraw(s, 0x92a);
                    s.set_word(SETTINGS_BF28, 1);
                }
                redraw(s, 0x149)
            } else {
                redraw(s, 0x433)
            }
        }
        Body::Eb00 => {
            if s.class() == 0x169 { return redraw(s, 0x14f); }
            let step = if s.class() == 0x168 && s.byte(SETTINGS_1077C) == 0 {
                0
            } else if s.class() == 0x168 && s.byte(SETTINGS_1077C) == 1 {
                1
            } else {
                2
            };
            s.set_byte(SETTINGS_1077C, step);
            let screen = if s.word(SETTINGS_10774) == 1 { 0x151 } else { 0x150 };
            redraw(s, screen)
        }
        Body::Ec04 => {
            if s.word(SETTINGS_BB6C).wrapping_sub(5) <= 1 && !idle(s) { return; }
            if s.class() == 5 && s.token() == 0x80 && s.word(SETTINGS_B0D0) == 15 { s.call_d38d28(0xa00); }
            redraw(s, 0x407)
        }
        Body::Ec78 => if idle(s) {
            let screen = if s.word(SETTINGS_FD20) == 1 { 0x41b } else { 0x41d };
            redraw(s, screen)
        },
        Body::Ecb4 => {
            s.call_d38d28(0xa00);
            if idle(s) {
                let screen = if s.word(SETTINGS_FD20) == 1 { 0x419 } else { 0x421 };
                redraw(s, screen)
            }
        }
        Body::Ed08 => if idle(s) {
            let screen = if s.word(SETTINGS_FD20) == 1 || s.word(SETTINGS_FD24) == 1 { 0x41a } else { 0x420 };
            redraw(s, screen)
        },
        Body::Ed8c => if idle(s) && s.current(0x20d, 0) != 1 { redraw(s, 0x42c) },
        Body::Ee60 => if idle(s) { let screen = if s.class() == 0xb6 { 0x36d } else { 0x444 }; redraw(s, screen) },
        Body::Eeb4 => if idle(s) { let screen = if s.class() == 0x131 { 0x36d } else { 0x43f }; redraw(s, screen) },
        Body::Ef54 => pending(s, 0x403),
        Body::Eff8 => if idle(s) { pending(s, 0x44c) },
        Body::F0d8 => if !staged(s) {
            if s.class() == 0x24b || s.class() == 0x24c || s.class() == 0x24d || s.class() == 0x24e || s.class() == 0x249 {
                if s.word(SETTINGS_E4EC) != 1 { redraw(s, 0x90e); }
            }
            redraw(s, 0x409)
        },
        Body::F174 => if !staged(s) { redraw(s, 0x40a) },
        Body::F198 => if !staged(s) && s.word(SETTINGS_E4EC) != 1 { redraw(s, 0x90e) },
        Body::F1d4 => gated(s, |s| redraw(s, 0x115), |s| { mark(s); review(s) }, review),
        Body::F310 => gated(s, |s| redraw(s, 0x116), |s| { mark(s); redraw(s, 0x120) }, held),
        Body::F3fc => gated(s, |s| redraw(s, 0x117), |s| { mark(s); redraw(s, 0x120) }, held),
        Body::F4e8 => gated(s, |s| { let screen = by_ui(s, 0x205, 0x118); redraw(s, screen) }, ui_redraw, ui_redraw),
        Body::F5d0 => gated(s, |s| redraw(s, 0x110), |s| { mark(s); finish(s) }, held),
        Body::F6c0 => {
            let source = if s.word(SOURCE_SELECT) == 0 { SETTINGS_B0D0 } else { SOURCE_STATE };
            if s.word(source) == 2 { gate_then(s, |s| { mark(s); finish(s) }, held) } else { redraw(s, 0x111) }
        }
        Body::F7dc => gated(
            s,
            |s| { let screen = if s.word(SETTINGS_FF88) == 1 { 0x50b } else { 0x134 }; redraw(s, screen) },
            |s| if s.word(UI_0) == 0x2c { redraw(s, 0x202) } else { s.call_d18640(); redraw(s, 0x104) },
            ui_redraw,
        ),
        Body::F8d8 => gated(s, |s| redraw(s, 0x114), |s| { mark(s); redraw(s, 0x104) }, held),
        Body::F9c4 => gated(s, |s| redraw(s, 0x112), |s| { mark(s); redraw(s, 0x104) }, held),
        Body::Fab0 => gated(s, |s| redraw(s, 0x113), |s| { mark(s); redraw(s, 0x104) }, held),
        Body::Fb9c => gated(s, |s| redraw(s, 0x437), |s| { s.call_d18640(); finish(s) }, held),
        Body::Fc58 => gated(s, |s| redraw(s, 0x11a), held, held),
        Body::Fd0c => if !staged(s) { s.dialog(Dialog(0x302)) },
        Body::Fd60 => if s.word(UI_0) != 0x2c { redraw(s, 0x14d) },
        Body::Fd80 => if s.word(SETTINGS_B0D0).wrapping_sub(1) > 1 { s.dialog(Dialog(0x381)) },
        Body::Fdb4 => gated(s, |s| redraw(s, 0x11b), |s| { mark(s); ui_redraw(s); s.call_d1f0e0() }, ui_redraw),
        Body::Fec4 => gated(
            s,
            |s| {
                let listed = s.class() == 0x21a || s.class() == 0x21b || s.class() == 0x21c || s.class() == 0x21d;
                redraw(s, if listed { 0x436 } else { 0x435 })
            },
            |s| {
                s.call_d18640();
                if s.byte(UI_338) == 0 { return redraw(s, 0x104); }
                let source = match s.word(UI_100) {
                    0 => s.word(UI_FC) == 0,
                    1 => s.word(UI_104).wrapping_sub(0xd0) <= 1,
                    _ => false,
                };
                let screen = if source && s.current(0x1d8, 0) == 2 { 0x104 } else { 0x129 };
                redraw(s, screen)
            },
            held,
        ),
    }
}

#[cfg(target_arch = "arm")]
mod stock {
    use super::{Byte, Dialog, Node, Screen, Services, Word};
    use core::ptr::{read_volatile, write_volatile};

    unsafe extern "C" {
        fn rb_call_preview_clear();
        fn rb_lifecycle_node() -> u32;
        fn rb_lifecycle_class() -> u32;
        fn rb_lifecycle_token() -> u32;
        fn rb_lifecycle_mode_d0() -> u32;
        fn rb_lifecycle_current(property: u32, bank: u32) -> u32;
        fn rb_call_redraw(screen: u32);
        fn rb_render_call_d297ac(dialog: u32);
        fn rb_render_call_d3cdfc(low: u32, high: u32) -> u32;
        fn rb_render_call_d38d28(code: u32);
        fn rb_render_call_d18640();
        fn rb_render_call_d1f0e0();
        fn rb_render_call_d18bc4();
        fn rb_render_call_d15904();
        fn rb_render_call_61d018() -> u32;
        fn rb_render_call_61d1a4() -> u32;
        fn rb_render_call_63c28c(value: u32) -> u32;
        fn rb_render_call_d3b198(code: u32, first: u32, second: u32);
    }

    pub(super) struct StockServices;

    impl Services for StockServices {
        fn word(&mut self, cell: Word) -> u32 { unsafe { read_volatile(cell.0 as *const u32) } }
        fn byte(&mut self, cell: Byte) -> u8 { unsafe { read_volatile(cell.0 as *const u8) } }
        fn set_word(&mut self, cell: Word, value: u32) { unsafe { write_volatile(cell.0 as *mut u32, value) } }
        fn set_byte(&mut self, cell: Byte, value: u8) { unsafe { write_volatile(cell.0 as *mut u8, value) } }
        fn clear_preview(&mut self) { unsafe { rb_call_preview_clear() } }
        fn node(&mut self) -> Node { Node(unsafe { rb_lifecycle_node() }) }
        fn class(&mut self) -> u32 { unsafe { rb_lifecycle_class() } }
        fn token(&mut self) -> u32 { unsafe { rb_lifecycle_token() } }
        fn mode_d0(&mut self) -> u32 { unsafe { rb_lifecycle_mode_d0() } }
        fn current(&mut self, property: u32, bank: u32) -> u32 { unsafe { rb_lifecycle_current(property, bank) } }
        fn redraw(&mut self, screen: Screen) { unsafe { rb_call_redraw(screen.0 as u32) } }
        fn dialog(&mut self, dialog: Dialog) { unsafe { rb_render_call_d297ac(dialog.0 as u32) } }
        fn state_in(&mut self, low: u32, high: u32) -> u32 { unsafe { rb_render_call_d3cdfc(low, high) } }
        fn call_d38d28(&mut self, code: u32) { unsafe { rb_render_call_d38d28(code) } }
        fn call_d18640(&mut self) { unsafe { rb_render_call_d18640() } }
        fn call_d1f0e0(&mut self) { unsafe { rb_render_call_d1f0e0() } }
        fn call_d18bc4(&mut self) { unsafe { rb_render_call_d18bc4() } }
        fn call_d15904(&mut self) { unsafe { rb_render_call_d15904() } }
        fn call_61d018(&mut self) -> u32 { unsafe { rb_render_call_61d018() } }
        fn call_61d1a4(&mut self) -> u32 { unsafe { rb_render_call_61d1a4() } }
        fn call_63c28c(&mut self, value: u32) -> u32 { unsafe { rb_render_call_63c28c(value) } }
        fn call_d3b198(&mut self, code: u32, first: u32, second: u32) { unsafe { rb_render_call_d3b198(code, first, second) } }
    }
}

/// With `rb_s2_progress`, counts a presenter row call in `xm1_trace_wire::display_progress`.
#[cfg(target_arch = "arm")]
#[inline(always)]
fn presented(_event: u32) {
    #[cfg(rb_s2_progress)]
    unsafe {
        use core::ptr::{read_volatile, write_volatile};
        use xm1_trace_wire::display_progress::*;
        let cell = |offset: u32| (ALIAS | (BASE + offset)) as *mut u32;
        let calls = read_volatile(cell(PRESENTER_CALLS)).wrapping_add(1);
        write_volatile(cell(PRESENTER_CALLS), calls);
        write_volatile(cell(PRESENTER_LAST_EVENT), _event);
        if calls == 1 { write_volatile(cell(PRESENTER_FIRST_TICK), read_volatile(0x400c_0800 as *const u32)); }
    }
}

#[cfg(target_arch = "arm")]
#[no_mangle]
pub extern "C" fn rb_render_present(event: u32) {
    presented(event);
    if let Err(halt) = present(&mut stock::StockServices, Event(event)) { crate::menu_engine::halt::halt(halt) }
}

#[cfg(target_arch = "arm")]
#[no_mangle]
pub extern "C" fn rb_render_present_d40094(event: u32) {
    presented(event);
    if let Err(halt) = present_d40094(&mut stock::StockServices, Event(event)) { crate::menu_engine::halt::halt(halt) }
}
