//! The task that records a clip: it takes the recording task's requests and the devices' interrupts, does what [`Clip`] asks
//! for, and answers. It never waits for a device or the card.

use crate::clip::{BusAddress, Clip, Coded, Command, End, Part, Ring, Taken};
use crate::engine::{self, Bank, Banks, Coder, Coding, CodingStep, FinishStep, Finishing, Port, Source};
use crate::file::{FileTime, Indexes, ParameterSets, StoredLength, FIRST_DATA_BYTES, HEADER_BYTES, LENGTH_SECTOR, SECTOR};
use crate::format::Format;
use crate::sound::{self, Heard, Recording, Speed};

/// What the recording task waits for an answer to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Question {
    Open,
    Start,
    Picture,
    Stop,
    Close,
}

/// The bits of an answer that the recording task looks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status(pub u32);

impl Status {
    pub const DONE: Self = Self(0);
    pub const FAULT: Self = Self(1 << 1);
    pub const FULL: Self = Self(1 << 2 | 1 << 1);
    pub const CARD_FAULT: Self = Self(1 << 3 | 1 << 1);

    const fn of(end: End) -> Self {
        match end {
            End::Button | End::Play | End::TimeLimit | End::LowBattery | End::SwitchOff => Self::DONE,
            End::CardFull => Self::FULL,
            End::WriteFailed | End::CardOut => Self::CARD_FAULT,
            End::CardTooSlow | End::SecondTooLarge | End::EngineSilent => Self::FAULT,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardOutcome {
    Done,
    /// The card has no room for it.
    Full,
    Failed,
    Out,
}

/// One operation. The next one follows its [`Event::Card`], and what it names stays until then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardWork<'a> {
    /// Creates the file, with this at its front.
    Begin(&'a [u8; HEADER_BYTES]),
    Append { from: BusAddress, bytes: u32 },
    AppendIndex(&'a [u8]),
    /// Gives the file its name and its present length.
    Commit,
    /// Writes [`LENGTH_SECTOR`](crate::file::LENGTH_SECTOR) in place.
    LengthSector(&'a [u8; SECTOR]),
    /// Writes the whole sectors of the header in place, without the first and [`LENGTH_SECTOR`](crate::file::LENGTH_SECTOR).
    Header(&'a [u8; HEADER_BYTES]),
    /// Writes the header's first sector in place.
    FirstSector(&'a [u8; HEADER_BYTES]),
    Close,
    Drop,
}

/// A list of [`codec`](crate::codec).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Converter {
    Record(Speed),
    Rest,
}

pub trait Devices {
    type Engine: engine::Port;
    type Sound: sound::Port;

    fn engine(&mut self) -> Self::Engine;
    fn sound(&mut self) -> Self::Sound;
    /// Returns when the converter has the whole list.
    fn converter(&mut self, list: Converter);
    /// Ends with [`Event::Thumbnail`].
    fn make_thumbnail(&mut self);
    /// [`Command::Store`]. Ends with [`Event::Copied`].
    fn copy(&mut self, from: Coded, to: BusAddress, stored: StoredLength);
    /// Ends with [`Event::Card`].
    fn card(&mut self, work: CardWork);
    fn answer(&mut self, to: Question, status: Status);
}

pub struct Opening<'a> {
    pub format: Format,
    /// Stock's rate value for the format.
    pub limit: u16,
    pub banks: Banks,
    pub spill: Part,
    pub ring: Ring,
    pub header: &'a mut [u8; HEADER_BYTES],
    /// Room for [`index_bytes`](crate::file::index_bytes), and nothing with [`Indexes::None`].
    pub index: &'a mut [u8],
    /// For [`CardWork::LengthSector`].
    pub sector: &'a mut [u8; SECTOR],
    pub indexes: Indexes,
    pub most_seconds: u32,
    pub most_bytes: u32,
    pub created: FileTime,
}

#[derive(Clone, Copy, Debug)]
pub enum Event<'a> {
    /// The answer to [`Question::Open`] follows when the sound runs.
    Open,
    Start,
    Picture(Source),
    Stop,
    Close { created: FileTime, tags: &'a [u8] },
    EngineNotice,
    /// Nothing came from the engine within [`PICTURE_LIMIT`](crate::engine::PICTURE_LIMIT).
    EngineLate,
    SoundPiece,
    /// Nothing came from the sound unit within [`PIECE_LIMIT`](crate::sound::PIECE_LIMIT).
    SoundLate,
    Thumbnail,
    Copied,
    Card(CardOutcome),
}

enum Engine<P> {
    Ready(Coder<P>),
    Coding(Coding<P>),
    Finishing(Finishing<P>),
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Leaving {
    No,
    /// The file is being closed or dropped.
    Asked,
    Done,
}

pub struct Task<'a, D: Devices, const SLOTS: usize> {
    devices: D,
    clip: Clip<'a, SLOTS>,
    format: Format,
    engine: Engine<D::Engine>,
    sound: Option<Recording<D::Sound>>,
    spill: Part,
    index: &'a mut [u8],
    created: FileTime,
    sets: Option<ParameterSets>,
    /// The beginning of the first second's sound.
    first: Option<[u8; FIRST_DATA_BYTES]>,
    sector: &'a mut [u8; SECTOR],
    /// Goes back to the engine when the picture has been copied.
    bank: Option<Bank>,
    copying: bool,
    /// It needs what comes with [`Event::Close`].
    held: Option<Command>,
    open_asked: bool,
    picture_asked: bool,
    stop_asked: bool,
    leaving: Leaving,
}

impl<'a, D: Devices, const SLOTS: usize> Task<'a, D, SLOTS> {
    /// [`Event::Open`] has to follow.
    pub fn new(mut devices: D, opening: Opening<'a>) -> Self {
        let Opening { format, limit, banks, spill, ring, header, index, sector, indexes, most_seconds, most_bytes, created } = opening;
        let engine = Engine::Ready(Coder::start(devices.engine(), format, limit, banks));
        Self {
            devices,
            clip: Clip::new(header, format, ring, most_seconds, most_bytes, indexes),
            format,
            engine,
            sound: None,
            spill,
            index,
            created,
            sets: None,
            first: None,
            sector,
            bank: None,
            copying: false,
            held: None,
            open_asked: false,
            picture_asked: false,
            stop_asked: false,
            leaving: Leaving::No,
        }
    }

    /// The task has answered [`Question::Close`].
    pub const fn is_done(&self) -> bool {
        matches!(self.leaving, Leaving::Done)
    }

    pub const fn end(&self) -> End {
        self.clip.end()
    }

    /// A notice or [`Event::EngineLate`] has to follow.
    pub const fn waits_for_engine(&self) -> bool {
        matches!(self.engine, Engine::Coding(_) | Engine::Finishing(_))
    }

    /// A piece or [`Event::SoundLate`] has to follow.
    pub const fn waits_for_sound(&self) -> bool {
        self.sound.is_some()
    }

    pub fn event(&mut self, event: Event) {
        match event {
            Event::Open => self.open_asked = true,
            Event::Start => self.devices.make_thumbnail(),
            Event::Thumbnail => self.devices.answer(Question::Start, self.status()),
            Event::Picture(source) => self.picture(source),
            Event::Stop => {
                self.stop_asked = true;
                self.clip.finish(End::Button);
            }
            Event::Close { created, tags } => {
                if let Some(command) = self.held.take() {
                    self.close(command, created, tags);
                }
            }
            Event::EngineNotice => self.engine_notice(),
            Event::EngineLate => self.engine_late(),
            Event::SoundPiece => self.sound_piece(),
            Event::SoundLate => {
                if let Some(sound) = self.sound.take() {
                    sound.break_off();
                    self.clip.silent();
                    self.devices.converter(Converter::Rest);
                }
            }
            Event::Copied => {
                self.copying = false;
                self.clip.stored();
                if let (Engine::Ready(coder), Some(bank)) = (&mut self.engine, self.bank.take()) {
                    coder.release(bank);
                }
            }
            Event::Card(outcome) => self.card_answered(outcome),
        }
        self.work();
    }

    fn status(&self) -> Status {
        Status::of(self.clip.end())
    }

    fn work(&mut self) {
        while self.held.is_none() {
            let Some(command) = self.clip.next() else { break };
            self.follow(command);
        }
        self.reply();
    }

    fn follow(&mut self, command: Command) {
        match command {
            Command::WriteHeaderSpace => self.devices.card(CardWork::Begin(self.clip.beginning())),
            Command::RecordSound { to, bytes } => self.record(Part { at: to, bytes }),
            Command::Store { from, to, stored } => {
                self.copying = true;
                self.devices.copy(from, to, stored);
            }
            Command::Write { from, piece } => {
                if self.first.is_none() {
                    let mut first = [0; FIRST_DATA_BYTES];
                    self.devices.engine().fetch(from, &mut first);
                    self.first = Some(first);
                }
                self.devices.card(CardWork::Append { from, bytes: piece.bytes() });
            }
            Command::WriteIndex { seconds } => match &self.sets {
                Some(sets) => self.devices.card(CardWork::AppendIndex(self.clip.index(seconds, self.created, sets, self.index))),
                None => self.clip.silent(),
            },
            Command::Commit => self.devices.card(CardWork::Commit),
            Command::WriteLength { seconds } => {
                self.clip.length_sector(seconds, &self.first.unwrap_or([0; FIRST_DATA_BYTES]), self.sector);
                self.devices.card(CardWork::LengthSector(self.sector));
            }
            Command::StopDevices => self.stop_devices(),
            Command::WriteHeader | Command::Close | Command::Drop if self.leaving == Leaving::No => {
                self.stop_devices();
                self.held = Some(command);
            }
            Command::WriteHeader => {}
            Command::WriteFirstSector => self.devices.card(CardWork::FirstSector(self.clip.beginning())),
            Command::WriteLastLength => {
                let (header, data) = self.sector.split_at_mut(SECTOR - FIRST_DATA_BYTES);
                header.copy_from_slice(&self.clip.beginning()[LENGTH_SECTOR..]);
                data.copy_from_slice(&self.first.unwrap_or([0; FIRST_DATA_BYTES]));
                self.devices.card(CardWork::LengthSector(self.sector));
            }
            Command::Close => self.devices.card(CardWork::Close),
            Command::Drop => self.devices.card(CardWork::Drop),
        }
    }

    #[inline(never)]
    fn close(&mut self, command: Command, created: FileTime, tags: &[u8]) {
        self.leaving = Leaving::Asked;
        if command != Command::WriteHeader {
            return self.follow(command);
        }
        match self.sets.as_ref().and_then(|sets| self.clip.header(created, sets, tags)) {
            Some(header) => self.devices.card(CardWork::Header(header)),
            None => self.clip.write_failed(),
        }
    }

    #[inline(never)]
    fn picture(&mut self, source: Source) {
        self.picture_asked = true;
        let taken = self.clip.picture();
        self.engine = match (core::mem::replace(&mut self.engine, Engine::Off), taken) {
            (Engine::Ready(coder), Taken::Code) => Engine::Coding(coder.code(source)),
            (engine, Taken::Code) => {
                self.clip.silent();
                engine
            }
            (engine, Taken::Lost | Taken::Enough) => engine,
        };
    }

    #[inline(never)]
    fn engine_notice(&mut self) {
        self.engine = match core::mem::replace(&mut self.engine, Engine::Off) {
            Engine::Coding(coding) => match coding.interrupt() {
                CodingStep::Busy(coding) => Engine::Coding(coding),
                CodingStep::Done { coder, picture, done } => {
                    self.bank = done;
                    self.sets = coder.parameter_sets().copied();
                    match picture {
                        Ok(coded) => self.clip.coded(coded),
                        Err(_) => self.clip.silent(),
                    }
                    Engine::Ready(coder)
                }
            },
            Engine::Finishing(finishing) => match finishing.interrupt() {
                FinishStep::Busy(finishing) => Engine::Finishing(finishing),
                FinishStep::Done(_) => Engine::Off,
            },
            engine => {
                engine::discard_notices(&mut self.devices.engine());
                engine
            }
        };
    }

    #[inline(never)]
    fn engine_late(&mut self) {
        match core::mem::replace(&mut self.engine, Engine::Off) {
            Engine::Coding(coding) => {
                coding.abandon();
                self.clip.silent();
            }
            Engine::Finishing(finishing) => drop(finishing.abandon()),
            engine => self.engine = engine,
        }
    }

    #[inline(never)]
    fn record(&mut self, buffer: Part) {
        match &mut self.sound {
            Some(sound) => {
                if sound.follow(buffer).is_err() {
                    self.clip.sound_late();
                }
            }
            None => {
                let speed = Speed::of(self.format);
                self.devices.converter(Converter::Record(speed));
                match Recording::start(self.devices.sound(), self.spill, buffer) {
                    Ok(sound) => self.sound = Some(sound),
                    Err(_) => {
                        self.clip.silent();
                        self.devices.converter(Converter::Rest);
                    }
                }
            }
        }
    }

    #[inline(never)]
    fn sound_piece(&mut self) {
        let Some(sound) = self.sound.take() else { return };
        match sound.interrupt() {
            Ok(Heard::More(sound)) => self.sound = Some(sound),
            Ok(Heard::Buffer(sound)) => {
                self.sound = Some(sound);
                self.clip.sound_done();
            }
            Ok(Heard::End(_)) => self.devices.converter(Converter::Rest),
            Err(_) => {
                self.clip.silent();
                self.devices.converter(Converter::Rest);
            }
        }
    }

    #[inline(never)]
    fn stop_devices(&mut self) {
        self.engine = match core::mem::replace(&mut self.engine, Engine::Off) {
            Engine::Ready(coder) => Engine::Finishing(coder.finish()),
            Engine::Coding(coding) => {
                coding.abandon();
                Engine::Off
            }
            engine => engine,
        };
        if let Some(sound) = &mut self.sound {
            sound.stop();
        }
    }

    #[inline(never)]
    fn card_answered(&mut self, outcome: CardOutcome) {
        if self.clip.is_done() && self.leaving == Leaving::Asked {
            self.leaving = Leaving::Done;
            let status = match (self.status(), outcome) {
                (Status::DONE, CardOutcome::Full | CardOutcome::Failed | CardOutcome::Out) => Status::CARD_FAULT,
                (status, _) => status,
            };
            return self.devices.answer(Question::Close, status);
        }
        match outcome {
            CardOutcome::Done => self.clip.written(),
            CardOutcome::Full => self.clip.card_full(),
            CardOutcome::Failed => self.clip.write_failed(),
            CardOutcome::Out => self.clip.card_out(),
        }
    }

    fn reply(&mut self) {
        let is_off = matches!(self.engine, Engine::Off) && self.sound.is_none();
        if self.open_asked && (self.sound.is_some() || self.held.is_some()) {
            self.open_asked = false;
            self.devices.answer(Question::Open, self.status());
        }
        if self.picture_asked && !self.copying && !matches!(self.engine, Engine::Coding(_)) {
            self.picture_asked = false;
            self.devices.answer(Question::Picture, self.status());
        }
        if self.stop_asked && is_off && self.held.is_some() {
            self.stop_asked = false;
            self.devices.answer(Question::Stop, self.status());
        }
    }
}
