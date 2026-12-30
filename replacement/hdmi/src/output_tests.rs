use crate::output::{Event, Fault, Order, Output, Outputs, Screen};
use crate::placement::PLANE;
use crate::{Format, Link, Signal};

const TELEVISION: Signal = Signal { format: Format::Interlaced1080At60, link: Link::Hdmi };
const OTHER: Signal = Signal { format: Format::Progressive480, link: Link::Dvi };

/// The camera around the owner: what is lit, what the interface was told, and what the cable and the screen are.
#[derive(Clone, Copy, Debug)]
struct Camera {
    outputs: Outputs,
    running: Option<Output>,
    lit: Option<Output>,
    interface_waits: bool,
    cable: Option<Signal>,
    screen: Screen,
    off: bool,
    dark: bool,
    changes: u32,
}

impl Camera {
    fn new() -> Self {
        Self {
            outputs: Outputs::default(),
            running: None,
            lit: Some(Output::Panel),
            interface_waits: false,
            cable: None,
            screen: Screen::Shooting,
            off: false,
            dark: false,
            changes: 0,
        }
    }

    fn give(&mut self, event: Event) -> Option<Order> {
        match event {
            Event::Plugged(signal) => self.cable = Some(signal),
            Event::Unplugged => self.cable = None,
            Event::Entered(screen) => self.screen = screen,
            Event::PowerOff => self.off = true,
            Event::Ended(result) => {
                let output = self.running.take().expect("no change runs");
                self.lit = result.ok().map(|()| output);
            }
            Event::EndedLate => {}
        }
        let order = self.outputs.handle(event);
        match order {
            Some(Order::Begin(output)) => {
                assert!(!self.interface_waits, "told twice of one change");
                self.interface_waits = true;
                self.start(output);
            }
            Some(Order::Continue(output)) => {
                assert!(self.interface_waits);
                self.start(output);
            }
            Some(Order::Draw(output, _)) => {
                assert_eq!(self.lit, Some(output));
                assert!(std::mem::take(&mut self.interface_waits));
            }
            Some(Order::ReportDark(_)) => {
                assert_eq!(self.lit, None);
                self.interface_waits = false;
                self.dark = true;
            }
            None => {}
        }
        order
    }

    fn start(&mut self, output: Output) {
        assert_eq!(self.running.replace(output), None, "two changes at once");
        assert!(!self.off || output == Output::Off, "starts {output:?} after OFF");
        self.dark = false;
        self.lit = None;
        self.changes += 1;
    }

    fn settle(&mut self) {
        let before = self.changes;
        while self.running.is_some() {
            self.give(Event::Ended(Ok(())));
            assert!(self.changes <= before + 2, "keeps changing");
        }
    }

    fn check_rest(&self) {
        assert!(!self.interface_waits, "the interface waits for ever: {self:?}");
        match (self.dark, self.off, self.screen, self.cable, self.lit) {
            (true, ..) => {}
            (false, true, .., Some(Output::Panel | Output::Off)) => {}
            (false, false, Screen::Playback, Some(signal), Some(Output::Television(shown))) => assert_eq!(signal, shown),
            (false, false, .., Some(Output::Panel)) => {}
            _ => panic!("wrong output: {self:?}"),
        }
    }
}

#[test]
fn every_order_of_seven_events_ends_with_one_lit_output_or_a_reported_fault() {
    const EVENTS: [Event; 11] = [
        Event::Plugged(TELEVISION),
        Event::Plugged(OTHER),
        Event::Unplugged,
        Event::Entered(Screen::Playback),
        Event::Entered(Screen::Shooting),
        Event::PowerOff,
        Event::EndedLate,
        Event::Ended(Ok(())),
        Event::Ended(Err(Fault::Frame)),
        Event::Ended(Err(Fault::PanelSteps)),
        Event::Ended(Err(Fault::Clock)),
    ];
    fn walk(camera: Camera, left: u32) {
        let mut settled = camera;
        settled.settle();
        settled.check_rest();
        if left == 0 {
            return;
        }
        for event in EVENTS {
            let mut next = camera;
            let allowed = match event {
                Event::Plugged(_) => camera.cable.is_none(),
                Event::Ended(_) => camera.running.is_some(),
                Event::PowerOff => !camera.off,
                Event::EndedLate => camera.dark,
                _ => true,
            };
            if allowed {
                next.give(event);
                walk(next, left - 1);
            }
        }
    }
    walk(Camera::new(), 7);
}

fn in_playback_on_television() -> Camera {
    let mut camera = Camera::new();
    camera.give(Event::Plugged(TELEVISION));
    assert_eq!(camera.give(Event::Entered(Screen::Playback)), Some(Order::Begin(Output::Television(TELEVISION))));
    camera
}

#[test]
fn shooting_stays_on_the_panel_with_the_cable_in() {
    let mut camera = Camera::new();
    assert_eq!(camera.give(Event::Plugged(TELEVISION)), None);
    assert_eq!(camera.lit, Some(Output::Panel));
}

#[test]
fn a_lost_cable_during_the_change_brings_the_panel_back_without_a_drawing_in_between() {
    let mut camera = in_playback_on_television();
    assert_eq!(camera.give(Event::Unplugged), None);
    assert_eq!(camera.give(Event::Ended(Ok(()))), Some(Order::Continue(Output::Panel)));
    assert_eq!(camera.give(Event::Ended(Ok(()))), Some(Order::Draw(Output::Panel, None)));
}

#[test]
fn ten_plug_events_in_one_change_cause_at_most_one_more() {
    let mut camera = in_playback_on_television();
    for _ in 0..5 {
        camera.give(Event::Unplugged);
        camera.give(Event::Plugged(OTHER));
    }
    assert_eq!(camera.give(Event::Ended(Ok(()))), Some(Order::Continue(Output::Television(OTHER))));
    assert_eq!(camera.give(Event::Ended(Ok(()))), Some(Order::Draw(Output::Television(OTHER), None)));
    assert_eq!(camera.changes, 2);
}

#[test]
fn a_television_without_a_picture_stays_unused_until_the_cable_has_been_out() {
    let mut camera = in_playback_on_television();
    assert_eq!(camera.give(Event::Ended(Err(Fault::Frame))), Some(Order::Continue(Output::Panel)));
    assert_eq!(camera.give(Event::Ended(Ok(()))), Some(Order::Draw(Output::Panel, Some(Fault::Frame))));
    camera.give(Event::Entered(Screen::Shooting));
    assert_eq!(camera.give(Event::Entered(Screen::Playback)), None);
    camera.give(Event::Unplugged);
    assert_eq!(camera.give(Event::Plugged(TELEVISION)), Some(Order::Begin(Output::Television(TELEVISION))));
}

#[test]
fn an_unfinished_panel_list_or_a_missing_clock_starts_nothing_more() {
    for fault in [Fault::PanelSteps, Fault::Clock] {
        let mut camera = in_playback_on_television();
        assert_eq!(camera.give(Event::Ended(Err(fault))), Some(Order::ReportDark(fault)));
        for event in [Event::Unplugged, Event::Plugged(OTHER), Event::Entered(Screen::Shooting), Event::PowerOff] {
            assert_eq!(camera.give(event), None);
        }
    }
}

#[test]
fn a_panel_list_that_ends_late_brings_the_panel_back() {
    let mut camera = in_playback_on_television();
    camera.give(Event::Ended(Err(Fault::PanelSteps)));
    assert_eq!(camera.give(Event::EndedLate), Some(Order::Begin(Output::Panel)));
}

#[test]
fn off_stops_the_television_and_starts_no_panel() {
    let mut camera = in_playback_on_television();
    camera.give(Event::Ended(Ok(())));
    assert_eq!(camera.give(Event::PowerOff), Some(Order::Begin(Output::Off)));
    camera.give(Event::Ended(Ok(())));
    assert_eq!(camera.give(Event::Unplugged), None);
}

#[test]
fn the_plane_lies_whole_and_centred_on_every_canvas() {
    for format in Format::ALL {
        let (canvas, plane) = (format.canvas().size, format.plane());
        assert_eq!(2 * plane.origin.x + plane.shown.width, canvas.width);
        assert_eq!(2 * plane.origin.y + plane.shown.height, canvas.height);
        assert_eq!(u32::from(plane.shown.width) * u32::from(PLANE.height), u32::from(plane.shown.height) * u32::from(PLANE.width));
    }
}
