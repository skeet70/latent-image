//! One use of the search, from the start of live view or a picture's development to its end.

use crate::aim::{Aim, Held, Quiet};
use crate::areas::{self, Main, Purpose, Query, Scale};
use crate::block::{self, Block, Device, Lost, Refused, Search};
use crate::choice::{Faces, SHOWN, USED};
use crate::history::History;
use crate::hit::Angle;
use crate::settings::{Average, Classifiers, Item, Settings};
use crate::steady;

pub trait Camera: Device + Quiet {
    /// The time in the kernel's ticks of 10 ms.
    fn ticks(&mut self) -> u32;
    fn held(&mut self) -> Held;
    /// Whether they are in memory now.
    fn load(&mut self, classifiers: Classifiers) -> bool;
    fn open_clock(&mut self) -> bool;
    fn close_clock(&mut self);
    fn attach_interrupt(&mut self);
    fn detach_interrupt(&mut self);
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum State {
    #[default]
    Closed,
    Ready,
    Searching,
    Done,
    /// A channel did not stop. The block is left alone until the camera starts anew.
    Lost,
}

#[derive(Clone, Copy, Debug)]
pub struct Request {
    pub search: Search,
    /// The search is on a finished picture.
    pub still: bool,
    /// A hit counts only with others before it.
    pub together: bool,
    /// A single hit with this score counts too.
    pub score: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    State,
    Setting,
    Camera,
    /// There is nothing to ask yet.
    NothingYet,
}

#[derive(Debug, Default)]
pub struct Session {
    pub state: State,
    settings: Settings,
    block: Block,
    aim: Aim,
    history: History,
    faces: Faces,
    /// The last list.
    listed: Faces,
    main: Main,
    /// The angle of the face that was shown first last.
    main_angle: Angle,
    scale: Scale,
    classifiers: Classifiers,
    request: Option<Request>,
}

impl Session {
    /// Sets every part. In place: a session is larger than the task's stack.
    pub fn begin(&mut self, byte: &dyn Fn(Item) -> u8, camera: &mut impl Camera) {
        self.settings.read(byte);
        self.block = Block::new();
        self.aim.begin(&self.settings);
        self.history.begin(camera.ticks());
        self.faces.clear();
        self.listed.clear();
        self.main = Main::default();
        self.main_angle = Angle::default();
        self.scale = Scale::default();
        self.classifiers = Classifiers::default();
        self.request = None;
        self.state = State::Closed;
    }

    pub fn start(&mut self, camera: &mut impl Camera, classifiers: Classifiers, front_only: bool) -> Result<(), Refusal> {
        if self.state != State::Closed {
            return Err(Refusal::State);
        }
        self.load(camera, classifiers)?;
        if !camera.open_clock() {
            return Err(Refusal::Camera);
        }
        if self.block.start(camera, classifiers, self.settings.threshold).is_err() {
            return Err(self.lose());
        }
        // The others know no face from the side.
        let front_only = front_only || classifiers != Classifiers::First;
        self.aim.start(classifiers, front_only, camera.held(), &self.settings);
        camera.attach_interrupt();
        self.state = State::Ready;
        Ok(())
    }

    /// Between two uses alone: the block reads the classifiers while it searches.
    pub fn load(&mut self, camera: &mut impl Camera, classifiers: Classifiers) -> Result<(), Refusal> {
        if self.state != State::Closed {
            return Err(Refusal::State);
        }
        if !camera.load(classifiers) {
            return Err(Refusal::Camera);
        }
        self.classifiers = classifiers;
        Ok(())
    }

    fn lose(&mut self) -> Refusal {
        self.state = State::Lost;
        self.faces.clear();
        Refusal::Camera
    }

    pub fn search(&mut self, camera: &mut impl Camera, request: Request) -> Result<(), Refusal> {
        if !matches!(self.state, State::Ready | State::Done) {
            return Err(Refusal::State);
        }
        match self.block.search(camera, &request.search, &self.aim.orders) {
            Ok(()) => {
                self.scale = Scale::of(request.search.size);
                self.request = Some(request);
                self.state = State::Searching;
                Ok(())
            }
            Err(Refused::Lost) => Err(self.lose()),
            Err(Refused::Format | Refused::Setting) => Err(Refusal::Setting),
        }
    }

    /// After the block's interrupt.
    pub fn collect(&mut self, camera: &mut impl Camera) {
        let Some(request) = self.request.filter(|_| self.state == State::Searching) else { return };
        let Ok((words, count)) = self.block.collect(camera) else {
            self.lose();
            return;
        };
        let now = camera.ticks();
        self.history.add(block::hits(&words[..count]), now, &self.settings);
        self.main.picture(&self.settings);
        let held = camera.held();
        self.aim.next(&self.history, self.main_angle, held, camera, &self.settings);
        self.faces.choose(&self.history, request.still, request.together, request.score, |taken| now.wrapping_sub(taken).wrapping_mul(10), &self.settings);
        let look = match self.settings.average {
            Average::Off => None,
            Average::Shown => Some((SHOWN, self.settings.shown)),
            Average::Used => Some((USED, self.settings.used)),
        };
        if let Some((look, steadiness)) = look {
            steady::average(&mut self.faces, look, &self.history, self.settings.average_over);
            steady::hold(&mut self.faces, look, &mut self.history, steadiness);
        }
        self.state = State::Done;
    }

    pub fn cancel(&mut self, camera: &mut impl Camera) {
        if self.state != State::Searching {
            return;
        }
        self.aim.stop(camera);
        match self.block.cancel(camera) {
            Ok(()) => self.state = State::Done,
            Err(Lost) => {
                self.lose();
            }
        }
    }

    /// Forgets all pictures.
    pub fn reset(&mut self, camera: &mut impl Camera) -> Result<(), Refusal> {
        if !matches!(self.state, State::Ready | State::Done) {
            return Err(Refusal::State);
        }
        self.history.reset(camera.ticks());
        self.faces.clear();
        self.main = Main::default();
        self.state = State::Ready;
        Ok(())
    }

    pub fn close(&mut self, camera: &mut impl Camera) -> Result<(), Refusal> {
        match self.state {
            State::Lost => return Ok(()),
            State::Ready | State::Done => {}
            State::Closed | State::Searching => return Err(Refusal::State),
        }
        self.aim.stop(camera);
        self.block.close(camera);
        camera.close_clock();
        camera.detach_interrupt();
        self.state = State::Closed;
        Ok(())
    }

    /// The timer of the time without a face has run out.
    pub fn quiet(&mut self) {
        self.aim.expired();
    }

    pub fn list(&mut self, purpose: Purpose, query: &Query) -> Result<&Faces, Refusal> {
        match self.state {
            State::Closed | State::Ready => Err(Refusal::NothingYet),
            State::Lost => {
                self.listed.clear();
                Ok(&self.listed)
            }
            State::Searching | State::Done => {
                let percent = self.settings.extent[self.classifiers as usize];
                let angle = areas::list(&mut self.listed, purpose, query, &self.faces, self.scale, &mut self.main, &self.history, percent, &self.settings);
                self.main_angle = angle.unwrap_or(self.main_angle);
                Ok(&self.listed)
            }
        }
    }
}
