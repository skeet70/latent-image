//! Shows display lists on the panel's two buffers: draws the hidden one, switches at a frame interrupt and frees the
//! other.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

use input::Tick;
use ui_drawing::{BufferIndex, DisplayList, Renderer, Surface, PANEL_PIXELS};

/// How long a frame interrupt is waited for, as stock's frame step does.
pub const FRAME_TICKS: u32 = 10;
/// A change of at most this many pixels may be drawn into a buffer that the panel could still be reading.
pub const SMALL_CHANGE: i32 = PANEL_PIXELS as i32 / 16;

/// Frame interrupts since start that a watch reported.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameCount(pub u32);

/// The display as the interface's task reaches it.
pub trait Display {
    /// Waits for the lock that keeps stock from drawing.
    fn lock(&mut self);
    fn unlock(&mut self);
    /// Whether stock's frames leave the buffers alone. Called with the lock held.
    fn set_owned(&mut self, owned: bool);
    /// The buffer on show, as stock's frame step keeps it.
    fn front(&self) -> BufferIndex;
    fn set_front(&mut self, buffer: BufferIndex);
    fn surface(&mut self, buffer: BufferIndex) -> Surface<'_>;
    /// Asks for `buffer` from the next frame interrupt on. A `watch_frame` after it counts no earlier interrupt.
    fn hand_off(&mut self, buffer: BufferIndex);
    /// Counts the next frame interrupt, once the display's registers are written.
    fn watch_frame(&mut self);
    fn frames(&self) -> FrameCount;
    /// The buffer that the display's register names.
    fn scanned(&self) -> Option<BufferIndex>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Shown {
    /// The list will be on the panel at the next frame interrupt.
    Accepted,
    /// The panel shows or will show an equal list.
    Unchanged,
    /// The buffers are not free. `poll` reports when they are.
    Busy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Progress {
    Nothing,
    /// The buffers became free.
    Free,
    /// The display did not take the last list. The next `show` draws again.
    Failed,
}

#[derive(Clone, Copy)]
struct Watch {
    before: FrameCount,
    armed: Tick,
}

#[derive(Clone, Copy)]
enum State {
    /// Stock draws.
    Stock,
    /// The output is being changed.
    Suspended,
    Rest,
    Switching { from: BufferIndex, to: BufferIndex, watch: Watch, repeated: bool },
    /// The panel may still read the buffer that was on show.
    Clearing { watch: Watch },
}

pub struct Committer {
    renderer: Renderer,
    state: State,
}

impl Committer {
    pub const fn new() -> Self {
        Self { renderer: Renderer::new(), state: State::Stock }
    }

    /// Takes the display from stock and shows `list`.
    pub fn take(&mut self, display: &mut impl Display, now: Tick, list: &DisplayList) {
        if matches!(self.state, State::Stock) {
            display.lock();
            display.set_owned(true);
            self.renderer.forget();
            self.draw(display, now, list);
        }
    }

    /// Leaves the display to stock, which has to draw both buffers. False while the buffers are not free.
    pub fn give_back(&mut self, display: &mut impl Display) -> bool {
        match self.state {
            State::Rest => {
                display.lock();
                display.set_owned(false);
                display.unlock();
                self.state = State::Stock;
                true
            }
            State::Stock => true,
            State::Suspended | State::Switching { .. } | State::Clearing { .. } => false,
        }
    }

    /// Leaves the buffers alone until `resume`.
    pub fn suspend(&mut self, display: &mut impl Display) {
        match self.state {
            State::Rest => self.state = State::Suspended,
            State::Switching { .. } | State::Clearing { .. } => {
                display.unlock();
                self.state = State::Suspended;
            }
            State::Stock | State::Suspended => {}
        }
    }

    /// The output is ready; both buffers will be painted whole.
    pub fn resume(&mut self, display: &mut impl Display) {
        if matches!(self.state, State::Suspended) {
            // The suspended frame may never have reached the display.
            if let Some(shown) = display.scanned() {
                display.lock();
                display.set_front(shown);
                display.unlock();
            }
            self.renderer.forget();
            self.state = State::Rest;
        }
    }

    pub fn show(&mut self, display: &mut impl Display, now: Tick, list: &DisplayList) -> Shown {
        match self.state {
            State::Rest => {
                if self.renderer.damage(display.front(), list).is_empty() {
                    return Shown::Unchanged;
                }
                display.lock();
            }
            State::Clearing { .. } => {
                if self.renderer.damage(display.front(), list).is_empty() {
                    return Shown::Unchanged;
                }
                if self.renderer.damage(other(display.front()), list).pixels() > SMALL_CHANGE {
                    return Shown::Busy;
                }
            }
            State::Stock | State::Suspended | State::Switching { .. } => return Shown::Busy,
        }
        self.draw(display, now, list);
        Shown::Accepted
    }

    /// Call at every wake of the task, and every few milliseconds while `next_poll` gives a time.
    pub fn poll(&mut self, display: &mut impl Display, now: Tick) -> Progress {
        match self.state {
            State::Switching { from, to, watch, repeated } => {
                let late = now.since(watch.armed) >= FRAME_TICKS;
                if display.frames() != watch.before || late && display.scanned() == Some(to) {
                    self.state = State::Clearing { watch: watch_frame(display, now) };
                } else if late && !repeated {
                    display.hand_off(to);
                    self.state = State::Switching { from, to, watch: watch_frame(display, now), repeated: true };
                } else if late {
                    display.set_front(display.scanned().unwrap_or(from));
                    self.renderer.forget();
                    self.rest(display);
                    return Progress::Failed;
                }
                Progress::Nothing
            }
            State::Clearing { watch } if display.frames() != watch.before || now.since(watch.armed) >= FRAME_TICKS => {
                self.rest(display);
                Progress::Free
            }
            State::Clearing { .. } | State::Stock | State::Suspended | State::Rest => Progress::Nothing,
        }
    }

    /// Ticks until the wait for a frame interrupt is over. `None` while the frame lock is free.
    pub fn next_poll(&self, now: Tick) -> Option<u32> {
        match self.state {
            State::Switching { watch, .. } | State::Clearing { watch } => Some(FRAME_TICKS.saturating_sub(now.since(watch.armed))),
            State::Stock | State::Suspended | State::Rest => None,
        }
    }

    /// Paints the hidden buffer and asks for it, with the lock held.
    fn draw(&mut self, display: &mut impl Display, now: Tick, list: &DisplayList) {
        let from = display.front();
        let to = other(from);
        self.renderer.draw(to, &mut display.surface(to), list);
        display.hand_off(to);
        display.set_front(to);
        self.state = State::Switching { from, to, watch: watch_frame(display, now), repeated: false };
    }

    fn rest(&mut self, display: &mut impl Display) {
        display.unlock();
        self.state = State::Rest;
    }
}

impl Default for Committer {
    fn default() -> Self {
        Self::new()
    }
}

/// An interrupt between the count and the watch ends the watch one frame late.
fn watch_frame(display: &mut impl Display, now: Tick) -> Watch {
    let before = display.frames();
    display.watch_frame();
    Watch { before, armed: now }
}

const fn other(buffer: BufferIndex) -> BufferIndex {
    match buffer {
        BufferIndex::First => BufferIndex::Second,
        BufferIndex::Second => BufferIndex::First,
    }
}
