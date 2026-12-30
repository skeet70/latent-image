use input::Tick;
use ui_commit::{Committer, Display, FrameCount, Progress, Shown, FRAME_TICKS, SMALL_CHANGE};
use ui_drawing::{BufferIndex, Colour, DisplayList, Pixel, Radius, Rect, Surface, PANEL_PIXELS};

type Pixels = Box<[Pixel; PANEL_PIXELS]>;

fn blank() -> Pixels {
    vec![Pixel::CLEAR; PANEL_PIXELS].into_boxed_slice().try_into().expect("the panel's size")
}

/// A panel that copies the shadow word at a frame interrupt and may read the buffer it leaves for one frame more.
struct Panel {
    buffers: [Pixels; 2],
    front: BufferIndex,
    register: BufferIndex,
    leaving: Option<BufferIndex>,
    shadow: BufferIndex,
    takes_hand_offs: bool,
    watches: u32,
    frames: u32,
    locked: bool,
    owned: bool,
}

impl Panel {
    fn new() -> Self {
        Self {
            buffers: [blank(), blank()],
            front: BufferIndex::First,
            register: BufferIndex::First,
            leaving: None,
            shadow: BufferIndex::First,
            takes_hand_offs: true,
            watches: 0,
            frames: 0,
            locked: false,
            owned: false,
        }
    }
    fn frame_interrupt(&mut self) {
        self.leaving = (self.shadow != self.register).then_some(self.register);
        self.register = self.shadow;
        self.frames += std::mem::take(&mut self.watches);
    }
    fn on_show(&self) -> &Pixels {
        &self.buffers[self.register as usize]
    }
    fn readable(&self) -> Vec<Pixels> {
        std::iter::once(self.register).chain(self.leaving).map(|buffer| self.buffers[buffer as usize].clone()).collect()
    }
}

impl Display for Panel {
    fn lock(&mut self) {
        assert!(!self.locked, "the task would wait for itself");
        self.locked = true;
    }
    fn unlock(&mut self) {
        assert!(self.locked, "the lock was not held");
        self.locked = false;
    }
    fn set_owned(&mut self, owned: bool) {
        assert!(self.locked, "a stock frame could be half way through");
        self.owned = owned;
    }
    fn front(&self) -> BufferIndex {
        self.front
    }
    fn set_front(&mut self, buffer: BufferIndex) {
        assert!(self.locked, "stock could write it too");
        self.front = buffer;
    }
    fn surface(&mut self, buffer: BufferIndex) -> Surface<'_> {
        assert!(self.locked && self.owned, "stock could draw too");
        Surface::new(&mut self.buffers[buffer as usize])
    }
    fn hand_off(&mut self, buffer: BufferIndex) {
        if self.takes_hand_offs {
            self.shadow = buffer;
        }
    }
    fn watch_frame(&mut self) {
        self.watches += 1;
    }
    fn frames(&self) -> FrameCount {
        FrameCount(self.frames)
    }
    fn scanned(&self) -> Option<BufferIndex> {
        Some(self.register)
    }
}

fn screen(background: u32, field: u32) -> DisplayList {
    let mut list = DisplayList::new();
    list.fill(Rect::PANEL, Radius::SQUARE, Colour::rgb(background));
    list.fill(Rect::new(40, 40, 60, 30), Radius::SQUARE, Colour::rgb(field));
    list
}
fn picture(background: u32, field: u32) -> Pixels {
    let mut pixels = blank();
    ui_drawing::Renderer::new().draw(BufferIndex::First, &mut Surface::new(&mut pixels), &screen(background, field));
    pixels
}

const RED: u32 = 0xff0000;
const GREEN: u32 = 0x00ff00;
const BLUE: u32 = 0x0000ff;
const START: Tick = Tick(u32::MAX - 20);

/// The display taken with a red screen, and free again.
fn taken() -> (Panel, Committer) {
    let (mut panel, mut committer) = (Panel::new(), Committer::new());
    committer.take(&mut panel, START, &screen(RED, GREEN));
    panel.frame_interrupt();
    assert_eq!(committer.poll(&mut panel, START), Progress::Nothing);
    panel.frame_interrupt();
    assert_eq!(committer.poll(&mut panel, START), Progress::Free);
    (panel, committer)
}
fn after(ticks: u32) -> Tick {
    Tick(START.0.wrapping_add(ticks))
}

#[test]
fn a_new_screen_appears_at_a_frame_interrupt_and_never_half_drawn() {
    let (mut panel, mut committer) = taken();
    assert!(panel.on_show() == &picture(RED, GREEN));
    assert_eq!(committer.show(&mut panel, START, &screen(BLUE, GREEN)), Shown::Accepted);
    assert!(panel.on_show() == &picture(RED, GREEN));
    panel.frame_interrupt();
    assert!(panel.on_show() == &picture(BLUE, GREEN));
}

#[test]
fn no_sequence_of_screens_and_interrupts_paints_much_of_a_buffer_the_panel_reads() {
    let screens = [(RED, GREEN), (RED, BLUE), (BLUE, GREEN), (BLUE, RED)];
    for seed in 0..512_u32 {
        let (mut panel, mut committer) = taken();
        let mut asked = screens[0];
        for step in 0..5 {
            let choice = seed >> (2 * step) & 3;
            asked = screens[(choice as usize + step) % screens.len()];
            let before = panel.readable();
            committer.show(&mut panel, START, &screen(asked.0, asked.1));
            for (old, new) in before.iter().zip(panel.readable()) {
                let painted = old.iter().zip(new.iter()).filter(|(old, new)| old != new).count();
                assert!(painted <= SMALL_CHANGE as usize, "seed {seed}, step {step}: {painted} pixels");
            }
            if choice != 1 {
                panel.frame_interrupt();
                committer.poll(&mut panel, START);
            }
        }
        for _ in 0..4 {
            committer.show(&mut panel, START, &screen(asked.0, asked.1));
            panel.frame_interrupt();
            committer.poll(&mut panel, START);
        }
        assert!(panel.on_show() == &picture(asked.0, asked.1), "seed {seed}");
        assert!(!panel.locked);
    }
}

#[test]
fn one_changed_value_need_not_wait_for_the_old_buffer() {
    let (mut panel, mut committer) = taken();
    committer.show(&mut panel, START, &screen(RED, BLUE));
    panel.frame_interrupt();
    committer.poll(&mut panel, START);
    assert_eq!(committer.show(&mut panel, START, &screen(BLUE, GREEN)), Shown::Busy);
    assert_eq!(committer.show(&mut panel, START, &screen(RED, GREEN)), Shown::Accepted);
}

#[test]
fn an_equal_screen_costs_no_frame() {
    let (mut panel, mut committer) = taken();
    assert_eq!(committer.show(&mut panel, START, &screen(RED, GREEN)), Shown::Unchanged);
    assert!(!panel.locked);
    assert_eq!(committer.next_poll(START), None);
}

#[test]
fn a_switch_the_panel_made_counts_without_its_interrupt() {
    let (mut panel, mut committer) = taken();
    committer.show(&mut panel, START, &screen(BLUE, GREEN));
    panel.watches = 0;
    panel.frame_interrupt();
    assert_eq!(committer.poll(&mut panel, after(FRAME_TICKS - 1)), Progress::Nothing);
    assert!(panel.locked);
    committer.poll(&mut panel, after(FRAME_TICKS));
    assert_eq!(committer.poll(&mut panel, after(2 * FRAME_TICKS)), Progress::Free);
    assert_eq!(committer.show(&mut panel, after(2 * FRAME_TICKS), &screen(BLUE, GREEN)), Shown::Unchanged);
}

#[test]
fn a_display_that_does_not_switch_is_reported_and_drawn_again_later() {
    let (mut panel, mut committer) = taken();
    let on_show = panel.register;
    panel.takes_hand_offs = false;
    committer.show(&mut panel, START, &screen(BLUE, GREEN));
    assert_eq!(committer.next_poll(START), Some(FRAME_TICKS));
    assert_eq!(committer.poll(&mut panel, after(FRAME_TICKS)), Progress::Nothing);
    assert_eq!(committer.poll(&mut panel, after(2 * FRAME_TICKS)), Progress::Failed);
    assert!(!panel.locked);
    assert_eq!(panel.front, on_show);
    panel.takes_hand_offs = true;
    assert_eq!(committer.show(&mut panel, after(300), &screen(BLUE, GREEN)), Shown::Accepted);
    panel.frame_interrupt();
    assert!(panel.on_show() == &picture(BLUE, GREEN));
}

#[test]
fn stock_gets_the_display_back_when_the_buffers_are_free() {
    let (mut panel, mut committer) = taken();
    committer.show(&mut panel, START, &screen(BLUE, GREEN));
    assert!(!committer.give_back(&mut panel));
    for _ in 0..2 {
        panel.frame_interrupt();
        committer.poll(&mut panel, START);
    }
    assert!(committer.give_back(&mut panel));
    assert!(!panel.owned && !panel.locked);
    assert_eq!(panel.front, panel.register);
    // What stock draws in the meantime is painted over.
    panel.buffers = [blank(), blank()];
    committer.take(&mut panel, START, &screen(BLUE, GREEN));
    panel.frame_interrupt();
    assert!(panel.on_show() == &picture(BLUE, GREEN));
}

#[test]
fn a_frame_lost_in_a_change_of_output_does_not_turn_the_buffers_round() {
    let (mut panel, mut committer) = taken();
    panel.takes_hand_offs = false;
    committer.show(&mut panel, START, &screen(BLUE, GREEN));
    committer.suspend(&mut panel);
    panel.takes_hand_offs = true;
    committer.resume(&mut panel);
    let on_show = panel.on_show().clone();
    assert_eq!(committer.show(&mut panel, START, &screen(BLUE, GREEN)), Shown::Accepted);
    assert!(panel.on_show() == &on_show);
    panel.frame_interrupt();
    assert!(panel.on_show() == &picture(BLUE, GREEN));
}

#[test]
fn a_change_of_output_finds_the_lock_free_and_gets_whole_screens_afterwards() {
    for polls in 0..3 {
        let (mut panel, mut committer) = taken();
        committer.show(&mut panel, START, &screen(BLUE, GREEN));
        for _ in 0..polls {
            panel.frame_interrupt();
            committer.poll(&mut panel, START);
        }
        committer.suspend(&mut panel);
        assert!(!panel.locked);
        assert_eq!(committer.show(&mut panel, START, &screen(RED, GREEN)), Shown::Busy);
        panel.frame_interrupt();
        panel.buffers = [blank(), blank()];
        committer.resume(&mut panel);
        assert_eq!(committer.show(&mut panel, START, &screen(BLUE, GREEN)), Shown::Accepted);
        panel.frame_interrupt();
        assert!(panel.on_show() == &picture(BLUE, GREEN));
    }
}
