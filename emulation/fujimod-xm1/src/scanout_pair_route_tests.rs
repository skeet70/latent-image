use super::*;

/// A display that presents `frames[step]` with `open[step]` calls open after `step` wait steps, and no frame and
/// no open call past the lists.
struct Display { frames: Vec<Option<&'static str>>, open: Vec<usize>, step: usize }

impl Display {
    fn new(frames: &[Option<&'static str>]) -> Self { Self { frames: frames.to_vec(), open: Vec::new(), step: 0 } }
    fn with_open(frames: &[Option<&'static str>], open: &[usize]) -> Self { Self { open: open.to_vec(), ..Self::new(frames) } }
}

impl Presenting for Display {
    fn presented(&mut self) -> Result<Option<String>, String> {
        Ok(self.frames.get(self.step).copied().flatten().map(str::to_owned))
    }
    fn open_calls(&self) -> usize { self.open.get(self.step).copied().unwrap_or(0) }
    fn wait(&mut self) -> Result<(), String> {
        self.step += 1;
        Ok(())
    }
}

#[test]
fn a_frame_anchors_once_it_is_still_presented_one_step_later() {
    let mut display = Display::new(&[None, Some("setup"), Some("setup")]);
    assert_eq!(anchor(&mut display, None), Ok((2, Some("setup".into()))));
}

#[test]
fn the_frame_before_the_input_does_not_anchor() {
    let mut display = Display::new(&[Some("old"), Some("old"), Some("new"), Some("new")]);
    assert_eq!(anchor(&mut display, Some("old")), Ok((3, Some("new".into()))));
}

#[test]
fn an_animation_anchors_on_its_last_frame() {
    let mut display = Display::new(&[Some("a"), Some("b"), Some("c"), Some("c")]);
    assert_eq!(anchor(&mut display, Some("old")), Ok((3, Some("c".into()))));
}

#[test]
fn a_frame_with_a_call_open_does_not_anchor() {
    let mut display = Display::with_open(&[Some("a"), Some("a"), Some("a")], &[0, 1, 0]);
    assert_eq!(anchor(&mut display, None), Ok((2, Some("a".into()))));
}

#[test]
fn an_input_that_produces_no_frame_stops_at_the_bound() {
    let mut display = Display::new(&[Some("same"); FRAME_WAIT_LIMIT as usize + 1]);
    assert_eq!(anchor(&mut display, Some("same")), Ok((FRAME_WAIT_LIMIT, Some("same".into()))));
    assert_eq!(display.step, FRAME_WAIT_LIMIT as usize);
}
