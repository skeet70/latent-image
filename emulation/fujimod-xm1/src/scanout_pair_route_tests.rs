use super::*;
use fujimod_xm1::stimulus::{EventWait, GuestEvent, await_event};

/// A display that presents `frames[step]` with `open[step]` calls open after `step` wait steps, and no frame and
/// no open call past the lists.
struct Display { frames: Vec<Option<&'static str>>, open: Vec<usize>, step: usize, anchor: FrameAnchor }

impl Display {
    fn new(before: Option<&str>, frames: &[Option<&'static str>]) -> Self {
        Self { frames: frames.to_vec(), open: Vec::new(), step: 0, anchor: FrameAnchor::after(before.map(str::to_owned)) }
    }
    fn with_open(frames: &[Option<&'static str>], open: &[usize]) -> Self { Self { open: open.to_vec(), ..Self::new(None, frames) } }
}

impl GuestEvent for Display {
    type Event = String;
    fn occurred(&mut self) -> Result<Option<String>, String> {
        let frame = self.frames.get(self.step).copied().flatten().map(str::to_owned);
        Ok(self.anchor.observe(frame, self.open.get(self.step).copied().unwrap_or(0)))
    }
    fn wait(&mut self) -> Result<(), String> {
        self.step += 1;
        Ok(())
    }
}

fn produced(waits: u32, frame: &str) -> Result<EventWait<String>, String> { Ok(EventWait { waits, event: Some(frame.into()) }) }

#[test]
fn a_frame_anchors_once_it_is_still_presented_one_step_later() {
    let mut display = Display::new(None, &[None, Some("setup"), Some("setup")]);
    assert_eq!(await_event(&mut display, FRAME_WAIT_LIMIT), produced(2, "setup"));
}

#[test]
fn the_frame_before_the_input_does_not_anchor() {
    let mut display = Display::new(Some("old"), &[Some("old"), Some("old"), Some("new"), Some("new")]);
    assert_eq!(await_event(&mut display, FRAME_WAIT_LIMIT), produced(3, "new"));
}

#[test]
fn an_animation_anchors_on_its_last_frame() {
    let mut display = Display::new(Some("old"), &[Some("a"), Some("b"), Some("c"), Some("c")]);
    assert_eq!(await_event(&mut display, FRAME_WAIT_LIMIT), produced(3, "c"));
}

#[test]
fn a_frame_with_a_call_open_does_not_anchor() {
    let mut display = Display::with_open(&[Some("a"), Some("a"), Some("a")], &[0, 1, 0]);
    assert_eq!(await_event(&mut display, FRAME_WAIT_LIMIT), produced(2, "a"));
}

#[test]
fn an_input_that_produces_no_frame_stops_at_the_bound() {
    let mut display = Display::new(Some("same"), &[Some("same"); FRAME_WAIT_LIMIT as usize + 1]);
    assert_eq!(await_event(&mut display, FRAME_WAIT_LIMIT), Ok(EventWait { waits: FRAME_WAIT_LIMIT, event: None }));
    assert_eq!(display.step, FRAME_WAIT_LIMIT as usize);
}

#[test]
fn a_last_poll_event_is_valid_but_a_legacy_last_poll_receipt_is_ambiguous() {
    let mut frames = vec![Some("old"); FRAME_WAIT_LIMIT as usize - 1];
    frames.extend([Some("new"), Some("new")]);
    let mut display = Display::new(Some("old"), &frames);
    assert_eq!(await_event(&mut display, FRAME_WAIT_LIMIT).unwrap().require(), Ok((FRAME_WAIT_LIMIT, "new".into())));
    assert!(checkpoint_wait_admitted(RECEIPT_SCHEMA, FRAME_WAIT_LIMIT));
    assert!(!checkpoint_wait_admitted(LEGACY_RECEIPT_SCHEMA, FRAME_WAIT_LIMIT));
    assert!(checkpoint_wait_admitted(LEGACY_RECEIPT_SCHEMA, FRAME_WAIT_LIMIT - 1));
    assert!(!checkpoint_wait_admitted(RECEIPT_SCHEMA, FRAME_WAIT_LIMIT + 1));
    assert!(!checkpoint_wait_admitted(LEGACY_RECEIPT_SCHEMA, 0));
    assert!(!checkpoint_wait_admitted(RECEIPT_SCHEMA, 0));
    let mut timeout = Display::new(Some("old"), &[Some("old"); FRAME_WAIT_LIMIT as usize + 1]);
    assert!(await_event(&mut timeout, FRAME_WAIT_LIMIT).unwrap().require().is_err());
}
