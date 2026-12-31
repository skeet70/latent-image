use crate::{flicker::{self, key, Mains, Plane, Request, State, Status, Timing}, floor};
use std::cell::{Cell, RefCell};

/// A scene of 16 rows under lamps, with the settings read from a camera on 25 October.
struct Scene { frame: Cell<u32>, lamps: Cell<fn(u32, usize) -> u32>, forced: Cell<u8>, reads: RefCell<Vec<u32>> }

impl Scene {
    fn new(lamps: fn(u32, usize) -> u32) -> Self { Self { frame: Cell::new(0), lamps: Cell::new(lamps), forced: Cell::new(0), reads: RefCell::default() } }
}

impl flicker::Stock for Scene {
    fn key(&self, key: u32) -> u8 {
        self.reads.borrow_mut().push(key);
        if key == key::FORCED { return self.forced.get(); }
        [1, 0, 0, 10, 160, 30, 10, 35, 10, 2, 13, 6, 9, 5, 3][(key - key::SWITCHES) as usize]
    }
    fn timing(&self, table: Timing, _: u32, _: u8, mains: Mains) -> u8 {
        match (table, mains) { (Timing::Repeats, _) => 2, (Timing::Period, Mains::Hz50) => 3, (Timing::Period, Mains::Hz60) => 5 }
    }
    fn sum(&self, colour: usize, cell: usize) -> u32 { if colour == 1 { (self.lamps.get())(self.frame.get(), cell / 16) } else { 0 } }
    fn scaled(&self, sum: u32) -> u32 { sum }
}

fn request(level: u16) -> Request { Request { mode: 3, level, expected: Status::FOUND_50, ..Request::default() } }

fn watch(scene: &Scene, frames: u32, level: u16) -> Vec<Status> {
    let mut state = State::EMPTY;
    state.start(&request(level), scene);
    let mut plane: Plane = [0; 256];
    (0..frames).map(|frame| { scene.frame.set(frame); state.frame(&request(level), &mut plane, scene).status }).collect()
}

fn bands(period: u32) -> impl Fn(u32, usize) -> u32 { move |frame, row| 1000 + (frame + row as u32) % period * 100 }

#[test]
fn a_brightness_that_repeats_every_three_frames_is_50_hertz() {
    let answers = watch(&Scene::new(|frame, row| bands(3)(frame, row)), 40, 500);
    assert_eq!(answers[0], Status::TESTING_50);
    assert_eq!(answers.last(), Some(&Status::FOUND_50));
}

#[test]
fn one_that_repeats_every_five_is_60_hertz_after_50_was_tried() {
    let answers = watch(&Scene::new(|frame, row| bands(5)(frame, row)), 200, 500);
    let turned = answers.iter().position(|status| *status == Status::TESTING_60).expect("60 Hz is tried");
    assert!(answers[..turned].iter().all(|status| *status == Status::TESTING_50));
    assert_eq!(answers.last(), Some(&Status::FOUND_60));
}

#[test]
fn steady_light_is_neither() {
    assert_eq!(watch(&Scene::new(|_, _| 1000), 300, 500).last(), Some(&Status::NEITHER));
}

#[test]
fn a_level_outside_the_range_is_not_measured() {
    for level in [0, 300, 1600, 40_000] { assert_eq!(watch(&Scene::new(|_, _| 1000), 3, level), [Status::OUT_OF_RANGE; 3], "{level}"); }
    assert_ne!(watch(&Scene::new(|_, _| 1000), 1, 301), [Status::OUT_OF_RANGE]);
}

#[test]
fn a_forced_answer_needs_no_light() {
    let scene = Scene::new(|_, _| 0);
    scene.forced.set(4);
    assert_eq!(watch(&scene, 2, 0), [Status::FOUND_60; 2]);
}

#[test]
fn a_held_test_answers_with_the_expected_status_and_starts_again_there() {
    let scene = Scene::new(|_, _| 1000);
    let mut state = State::EMPTY;
    let mut plane: Plane = [0; 256];
    state.start(&request(500), &scene);
    let held = Request { hold: 1, expected: Status::FOUND_60, status: Status::NEITHER, ..request(500) };
    assert_eq!(state.frame(&held, &mut plane, &scene).status, Status::FOUND_60);
    assert_eq!(state.frame(&Request { expected: Status::FOUND_60, ..request(500) }, &mut plane, &scene).status, Status::TESTING_60);
}

struct Capture { darkest: [u32; 2], scene: bool }
impl floor::Stock for Capture {
    fn key(&self, key: u32) -> u8 {
        match key {
            floor::key::LIMIT => 200,
            floor::key::PERCENT => 50,
            floor::key::COLUMNS.. => (key - floor::key::COLUMNS) as u8 * 10,
            _ => (key - floor::key::OFFSETS) as u8,
        }
    }
    fn darkest(&self) -> [u32; 2] { self.darkest }
    fn takes_offset(&self, _: u32, _: u16) -> bool { self.scene }
    fn divide(&self, dividend: u32, divisor: u32) -> u32 { dividend / divisor }
}

#[test]
fn the_floor_is_the_darker_colour_raised_by_the_lens_offset_up_to_the_limit() {
    let request = floor::Request { extent: [20, 20], lens_reference: 25, calibration: [250, 0], ..Default::default() };
    let answer = |darkest, scene| floor::answer(&request, &Capture { darkest, scene });
    assert_eq!(answer([40_000, 80_000], false), 200);
    assert_eq!(answer([80_000, 40_000], false), 200);
    // Calibration 250 is the third row, reference 25 the fourth column.
    assert_eq!(answer([40_000, 80_000], true), 23 * 64 + 200);
    assert_eq!(answer([40_000_000, 40_000_000], false), 200 * 64);
}
