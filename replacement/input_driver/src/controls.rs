//! The driver's codes and readings as `input`'s events, with a snapshot for a reader that missed some.
use crate::table::Code;
use core::num::{NonZeroI8, NonZeroU8};
use input::{Dial, Direction, FlashLever, InputEvent, InputKind, Key, KeyChange, KeySet, ModePosition, Shutter, ShutterStage, Snapshot, Tick};

/// Scans, 25 ms each, that a contact must read open before its release counts.
const OPEN_SCANS: u8 = 2;
/// 200 ms.
const MODE_SCANS: u8 = 8;
/// The repeat times the interface asks `Driver::set_repeat` for, in ms.
pub const ARROW_REPEAT: (i32, i32) = (600, 200);
pub const ARROWS: [Code; 4] = [Code::UP, Code::DOWN, Code::LEFT, Code::RIGHT];

/// One scan's readings, unsettled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Readings {
    pub half_closed: bool,
    pub full_closed: bool,
    pub mode: Option<ModePosition>,
}

pub fn mode_position(code: Code) -> Option<ModePosition> {
    Some(match code.0 {
        0x302 => ModePosition::Auto,
        0x304 => ModePosition::Scene,
        0x306 => ModePosition::SrAuto,
        0x307 => ModePosition::Portrait,
        0x308 => ModePosition::Landscape,
        0x309 => ModePosition::Sport,
        0x30e => ModePosition::Program,
        0x30f => ModePosition::Shutter,
        0x310 => ModePosition::Aperture,
        0x312 => ModePosition::Manual,
        0x317 => ModePosition::Custom,
        0x31c => ModePosition::Advanced,
        _ => return None,
    })
}

fn key(code: Code) -> Option<Key> {
    Some(match code {
        Code::UP => Key::Up,
        Code::DOWN => Key::Down,
        Code::LEFT => Key::Left,
        Code::RIGHT => Key::Right,
        Code::MENU_OK => Key::MenuOk,
        Code::DISP_BACK => Key::DispBack,
        Code::Q => Key::Q,
        Code::FN => Key::Fn,
        Code::PLAY => Key::Play,
        Code::MOVIE => Key::Movie,
        Code::SUB_DIAL => Key::SubDial,
        _ => return None,
    })
}

/// Up to `N` events. When one does not fit, all of them give way to one `Lost`.
struct Queue<const N: usize> {
    events: [Option<InputEvent>; N],
    first: usize,
    count: usize,
    lost: Option<Tick>,
}
impl<const N: usize> Queue<N> {
    const EMPTY: Self = Self { events: [None; N], first: 0, count: 0, lost: None };
    fn push(&mut self, event: InputEvent) {
        if self.lost.is_some() { return; }
        if self.count == N {
            *self = Self { lost: Some(event.at), ..Self::EMPTY };
            return;
        }
        self.events[(self.first + self.count) % N] = Some(event);
        self.count += 1;
    }
    fn pop(&mut self) -> Option<InputEvent> {
        if let Some(at) = self.lost.take() { return Some(InputEvent { at, kind: InputKind::Lost }); }
        if self.count == 0 { return None; }
        let event = self.events[self.first].take();
        self.first = (self.first + 1) % N;
        self.count -= 1;
        event
    }
}

/// The caller keeps the scan, the shutter interrupts and the reader from entering at the same time.
pub struct Controls<const N: usize> {
    state: Snapshot,
    /// Scans each contact has read open since its last press.
    open: [u8; 2],
    mode_seen: (Option<ModePosition>, u8),
    queue: Queue<N>,
}
impl<const N: usize> Default for Controls<N> {
    fn default() -> Self { Self::NEW }
}
impl<const N: usize> Controls<N> {
    pub const NEW: Self = Self {
        state: Snapshot { keys: KeySet::EMPTY, shutter: ShutterStage::Released, mode: None, flash: FlashLever::Lowered },
        open: [0; 2],
        mode_seen: (None, 0),
        queue: Queue::EMPTY,
    };

    /// The next event, with the state as it is now. After `Lost` no event from before this state follows.
    pub fn take(&mut self) -> Option<(InputEvent, Snapshot)> { self.queue.pop().map(|event| (event, self.state)) }

    fn emit(&mut self, at: Tick, kind: InputKind) { self.queue.push(InputEvent { at, kind }); }
    fn shutter(&mut self, at: Tick, change: Shutter) {
        self.state.shutter = match change {
            Shutter::HalfPressed | Shutter::FullReleased => ShutterStage::Half,
            Shutter::FullPressed => ShutterStage::Full,
            Shutter::HalfReleased => ShutterStage::Released,
        };
        self.emit(at, InputKind::Shutter(change));
    }

    /// Takes a code the driver delivered. The shutter's releases and the mode come from `scanned`, main dial turns from `turned`.
    pub fn delivered(&mut self, at: Tick, code: Code) {
        match code {
            Code::HALF => {
                self.open = [0; 2];
                if self.state.shutter == ShutterStage::Released { self.shutter(at, Shutter::HalfPressed); }
            }
            Code::FULL => {
                self.open = [0; 2];
                if self.state.shutter == ShutterStage::Released { self.shutter(at, Shutter::HalfPressed); }
                if self.state.shutter == ShutterStage::Half { self.shutter(at, Shutter::FullPressed); }
            }
            Code::SUB_DIAL_LEFT => self.turn(at, Dial::Sub, Direction::Left, 1),
            Code::SUB_DIAL_RIGHT => self.turn(at, Dial::Sub, Direction::Right, 1),
            _ if code == Code::FLASH_LEVER || code == Code::FLASH_LEVER.released() => {
                self.state.flash = if code == Code::FLASH_LEVER { FlashLever::Raised } else { FlashLever::Lowered };
                self.emit(at, InputKind::Flash(self.state.flash));
            }
            _ => self.key(at, code),
        }
    }
    fn key(&mut self, at: Tick, code: Code) {
        let (change, base) = if code.0 & 0x80 != 0 { (KeyChange::Released, code.0 & !0x80) } else if code.0 & 0x40 != 0 { (KeyChange::Repeated, code.0 & !0x40) } else { (KeyChange::Pressed, code.0) };
        let Some(key) = key(Code(base)) else { return };
        let was_down = self.state.keys.contains(key);
        match change {
            KeyChange::Pressed if !was_down => self.state.keys = self.state.keys.with(key),
            KeyChange::Released if was_down => self.state.keys = self.state.keys.without(key),
            KeyChange::Repeated if was_down && ARROWS.contains(&Code(base)) => {}
            _ => return,
        }
        self.emit(at, InputKind::Key(key, change));
    }

    pub fn turned(&mut self, at: Tick, positions: NonZeroI8) {
        self.turn(at, Dial::Main, if positions.get() > 0 { Direction::Right } else { Direction::Left }, positions.get().unsigned_abs());
    }
    fn turn(&mut self, at: Tick, dial: Dial, direction: Direction, steps: u8) {
        if let Some(steps) = NonZeroU8::new(steps) { self.emit(at, InputKind::Turn { dial, direction, steps }); }
    }

    pub fn scanned(&mut self, at: Tick, readings: Readings) {
        for (open, closed) in self.open.iter_mut().zip([readings.half_closed, readings.full_closed]) { *open = if closed { 0 } else { (*open + 1).min(OPEN_SCANS) }; }
        let [half_open, full_open] = self.open.map(|scans| scans == OPEN_SCANS);
        if self.state.shutter == ShutterStage::Full && full_open { self.shutter(at, Shutter::FullReleased); }
        if self.state.shutter == ShutterStage::Half && half_open && full_open { self.shutter(at, Shutter::HalfReleased); }

        let (last, scans) = self.mode_seen;
        let scans = if last == readings.mode { scans.saturating_add(1) } else { 1 };
        self.mode_seen = (readings.mode, scans);
        if let Some(mode) = readings.mode.filter(|mode| scans >= MODE_SCANS && self.state.mode != Some(*mode)) {
            self.state.mode = Some(mode);
            self.emit(at, InputKind::Mode(mode));
        }
    }
}
