#![deny(unsafe_code)]

use xm1_saclac_shared::{place_field, place_fields};
use crate::acquisition::live::LiveWork;
use crate::acquisition::{self, Acquisition, Branch, LiveSteps};
use crate::auxiliary::{self, Auxiliary};
use crate::image::{self, ImageJob, ImageOutcome, ImageRequest, ImageSignal, Interruption};
use crate::history::MeasurementHistory;
use crate::jobs::{self, Calculation, CalculationJob};
use crate::lanes::{Lane, Selection};
use crate::planner::{classify_mode, Cadence, Mode, ModeInputs, SamplingBand, Work};
use crate::profile::{FrameRate, ProfileSelection};
use crate::record::{self, Ports as RecordPorts};
use crate::source::{self, Source};
use crate::window::{self, Window};
use crate::round::{Environment, LaneSignal, LaneStatus, RecordEffect, Round};
use xm1_saclac_controllers::children::{ChildEvent, ChildOutcome, MeasurementControl, MeasurementUpdate};
use xm1_saclac_interface::{CommandKind, Completed, Completion, RecordHandle};

/// Everything the live measurement asks of the records, its peers and the search slot.
pub trait Effects: RecordPorts + image::Ports + window::Ports + auxiliary::Ports + source::Ports + acquisition::ports::Ports {
    fn fault(&mut self);

    /// The contrast search lane consumes the history after this event's record effects.
    fn search(&mut self, signal: LaneSignal<'_>, record: RecordHandle, history: &MeasurementHistory) -> LaneStatus;

    /// The adjustment block's pending flag at `0x016d8750`, which the round's selection reset
    /// reads as `0xf33094` does.
    fn adjustment_pending(&mut self) -> bool;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Bookkeeping { Disabled, Enabled }

/// The live measurement child: the round and its lanes.
#[cfg_attr(test, derive(Debug, PartialEq))]
pub struct Measurement {
    round: Round,
    history: MeasurementHistory,
    acquisition: Acquisition,
    acquisition_work: LiveWork,
    auxiliary: CalculationJob,
    auxiliary_work: Auxiliary,
    window: CalculationJob,
    window_work: Window,
    source: CalculationJob,
    source_work: Source,
    image: ImageJob,
    bookkeeping: Bookkeeping,
}

impl Measurement {
    #[allow(unsafe_code)]
    pub fn initialize(slot: &mut core::mem::MaybeUninit<Self>) {
        let _ = |value: &Self| { let Self { round: _, history: _, acquisition: _, acquisition_work: _, auxiliary: _, auxiliary_work: _, window: _, window_work: _, source: _, source_work: _, image: _, bookkeeping: _ } = value; };
        unsafe {
            Round::initialize(place_field!(slot, round));
            MeasurementHistory::initialize(place_field!(slot, history));
            Acquisition::initialize(place_field!(slot, acquisition), Branch::Live);
            LiveWork::initialize_in_place(place_field!(slot, acquisition_work));
            CalculationJob::initialize(place_field!(slot, auxiliary), Calculation::Auxiliary);
            Auxiliary::initialize_in_place(place_field!(slot, auxiliary_work));
            CalculationJob::initialize(place_field!(slot, window), Calculation::Window);
            Window::initialize(place_field!(slot, window_work));
            CalculationJob::initialize(place_field!(slot, source), Calculation::Source);
            Source::initialize_in_place(place_field!(slot, source_work));
            ImageJob::initialize(place_field!(slot, image));
            place_fields!(slot; bookkeeping = Bookkeeping::Disabled);
        }
    }

    #[cfg(test)]
    pub const fn new() -> Self {
        Self {
            round: Round::new(),
            history: MeasurementHistory::new(),
            acquisition: Acquisition::new(Branch::Live),
            acquisition_work: LiveWork::new(),
            auxiliary: CalculationJob::new(Calculation::Auxiliary),
            auxiliary_work: Auxiliary::new(),
            window: CalculationJob::new(Calculation::Window),
            window_work: Window::new(),
            source: CalculationJob::new(Calculation::Source),
            source_work: Source::new(),
            image: ImageJob::new(),
            bookkeeping: Bookkeeping::Disabled,
        }
    }

    pub fn handle(&mut self, event: ChildEvent<'_, MeasurementControl>, effects: &mut impl Effects) -> ChildOutcome {
        let Self { round, history, acquisition, acquisition_work, auxiliary, auxiliary_work, window, window_work, source, source_work, image, bookkeeping } = self;
        let mut lanes = Lanes { history, acquisition, acquisition_work, auxiliary, auxiliary_work, window, window_work, source, source_work, image, bookkeeping, effects };
        round.handle(event, &mut lanes)
    }

    pub const fn history(&self) -> &MeasurementHistory { &self.history }
}

struct Lanes<'a, E> {
    history: &'a mut MeasurementHistory,
    acquisition: &'a mut Acquisition,
    acquisition_work: &'a mut LiveWork,
    auxiliary: &'a mut CalculationJob,
    auxiliary_work: &'a mut Auxiliary,
    window: &'a mut CalculationJob,
    window_work: &'a mut Window,
    source: &'a mut CalculationJob,
    source_work: &'a mut Source,
    image: &'a mut ImageJob,
    bookkeeping: &'a mut Bookkeeping,
    effects: &'a mut E,
}

struct CalculationEffects<'a, 'c, E> {
    record: RecordHandle,
    completed: Option<Completed<'c>>,
    window: &'a mut Window,
    auxiliary: &'a mut Auxiliary,
    source: &'a mut Source,
    effects: &'a mut E,
}
impl<E: Effects> jobs::CalculationPorts for CalculationEffects<'_, '_, E> {
    fn effect(&mut self, calculation: Calculation, effect: jobs::Effect) {
        match calculation {
            Calculation::Window => self.window.effect(effect, self.record, self.completed, &mut *self.effects),
            Calculation::Auxiliary => self.auxiliary.effect(effect, self.record, self.completed, &mut *self.effects),
            Calculation::Source => self.source.effect(effect, self.record, self.completed, &mut *self.effects),
        }
    }
    fn source_due(&mut self) -> bool { self.source.due(&mut *self.effects) }
    fn result_changed(&mut self, calculation: Calculation) -> bool {
        match calculation {
            Calculation::Auxiliary => self.auxiliary.changed(),
            Calculation::Source => self.source.changed(),
            Calculation::Window => false,
        }
    }
}

impl<E: Effects> Lanes<'_, E> {
    fn calculation(&mut self, lane: Lane, signal: LaneSignal<'_>, record: RecordHandle) -> LaneStatus {
        let job = match lane { Lane::Auxiliary => &mut *self.auxiliary, Lane::Window => &mut *self.window, _ => &mut *self.source };
        let completed = if let LaneSignal::Completed(completed) = signal { Some(completed) } else { None };
        let mut ports = CalculationEffects { record, completed, window: &mut *self.window_work, auxiliary: &mut *self.auxiliary_work, source: &mut *self.source_work, effects: &mut *self.effects };
        let control = match signal {
            LaneSignal::Initialize => jobs::Control::Initialize,
            LaneSignal::Enable => jobs::Control::Enable,
            LaneSignal::Stop => jobs::Control::Stop,
            LaneSignal::Work(_) => jobs::Control::Run,
            LaneSignal::Completed(_) => return job_status(job.completed(&mut ports)),
            LaneSignal::Suspend | LaneSignal::Resume | LaneSignal::Command(_) => return LaneStatus::Unhandled,
        };
        match job.control(control, &mut ports) {
            Ok(outcome) => job_status(outcome),
            Err(_) => self.refuse(),
        }
    }

    fn acquisition(&mut self, signal: LaneSignal<'_>, record: RecordHandle) -> LaneStatus {
        let completed = if let LaneSignal::Completed(completed) = signal { Some(completed) } else { None };
        let mut ports = LiveSteps { record, completed, work: &mut *self.acquisition_work, ports: &mut *self.effects };
        let control = match signal {
            LaneSignal::Initialize => acquisition::Control::Initialize,
            LaneSignal::Enable => acquisition::Control::Enable,
            LaneSignal::Stop => acquisition::Control::Stop,
            LaneSignal::Work(Work::SecondaryAcquisition) => acquisition::Control::Secondary,
            LaneSignal::Work(_) => acquisition::Control::Primary,
            LaneSignal::Completed(completed) => {
                let completion = if completed.completion == Completion::Calculation88 { acquisition::Completion::Secondary } else { acquisition::Completion::Primary };
                return job_status(self.acquisition.completed(completion, &mut ports));
            }
            LaneSignal::Suspend | LaneSignal::Resume | LaneSignal::Command(_) => return LaneStatus::Unhandled,
        };
        match self.acquisition.control(control, &mut ports) {
            Ok(outcome) => job_status(outcome),
            Err(_) => self.refuse(),
        }
    }

    fn image(&mut self, signal: LaneSignal<'_>, record: RecordHandle) -> LaneStatus {
        let signal = match signal {
            LaneSignal::Initialize => ImageSignal::Initialize,
            LaneSignal::Enable => ImageSignal::Enable,
            LaneSignal::Stop => ImageSignal::Stop,
            LaneSignal::Work(_) => ImageSignal::Run,
            LaneSignal::Command(command) => match command.kind {
                CommandKind::Command14 => ImageSignal::Request(crate::stock::image_command(ImageRequest::Image, command.parameters)),
                CommandKind::Command2b => ImageSignal::Request(crate::stock::image_command(ImageRequest::Snapshot, command.parameters)),
                CommandKind::Command15 => ImageSignal::Interrupt {
                    interruption: Interruption::Cancel(crate::stock::cancel_argument(command.parameters)),
                    callback: crate::stock::interruption_callback(command.parameters),
                },
                CommandKind::Command16 => ImageSignal::Interrupt { interruption: Interruption::Stop, callback: crate::stock::interruption_callback(command.parameters) },
                _ => return LaneStatus::Unhandled,
            },
            LaneSignal::Completed(completed) => match completed.completion {
                Completion::Calculation8b => ImageSignal::Calculated,
                completion => ImageSignal::Imaged {
                    kind: if completion == Completion::Image47 { ImageRequest::Image } else { ImageRequest::Snapshot },
                    failed: xm1_saclac_interface::stock::round_image::image_failed(completed.parameters.bytes()),
                },
            },
            LaneSignal::Suspend | LaneSignal::Resume => return LaneStatus::Unhandled,
        };
        match self.image.signal(signal, record, &mut *self.effects) {
            ImageOutcome::Ignored => LaneStatus::Refused,
            ImageOutcome::Complete => LaneStatus::Complete,
            ImageOutcome::Pending => LaneStatus::Pending,
            ImageOutcome::Idle => LaneStatus::Idle,
            ImageOutcome::Fault => self.refuse(),
        }
    }

    fn bookkeeping(&mut self, signal: LaneSignal<'_>) -> LaneStatus {
        match (*self.bookkeeping, signal) {
            (Bookkeeping::Disabled, LaneSignal::Initialize | LaneSignal::Stop) => LaneStatus::Complete,
            (Bookkeeping::Disabled, LaneSignal::Enable) => { *self.bookkeeping = Bookkeeping::Enabled; LaneStatus::Complete }
            (Bookkeeping::Enabled, LaneSignal::Stop) => { *self.bookkeeping = Bookkeeping::Disabled; LaneStatus::Complete }
            (_, LaneSignal::Initialize | LaneSignal::Enable) => self.refuse(),
            _ => LaneStatus::Unhandled,
        }
    }

    fn refuse(&mut self) -> LaneStatus {
        self.effects.fault();
        LaneStatus::Refused
    }

    fn planned_mode(&mut self, record: RecordHandle) -> Mode {
        let profile = self.effects.profile(record);
        let automatic_sampling = profile.frame_rate_cadence.then(|| {
            let rate = self.effects.frame_interval(self.acquisition_work.timing()).map_or(FrameRate(0), |interval| interval.rate());
            SamplingBand::of(rate, self.effects.frame_rate_threshold())
        });
        classify_mode(ModeInputs { record_selected: profile.selection == ProfileSelection::Record, profile_selected: profile.profile_cadence, automatic_sampling })
    }
}

fn job_status(outcome: jobs::Outcome) -> LaneStatus {
    match outcome {
        jobs::Outcome::Complete => LaneStatus::Complete,
        jobs::Outcome::Pending => LaneStatus::Pending,
        jobs::Outcome::NoWork => LaneStatus::Idle,
        jobs::Outcome::Updated(Calculation::Source) => LaneStatus::Updated(MeasurementUpdate::Source),
        jobs::Outcome::Updated(_) => LaneStatus::Updated(MeasurementUpdate::Window),
        jobs::Outcome::SelectionUpdated => LaneStatus::Updated(MeasurementUpdate::NoPeerRequest),
        jobs::Outcome::Ignored => LaneStatus::Refused,
    }
}

impl<E: Effects> Environment for Lanes<'_, E> {
    fn signal(&mut self, lane: Lane, signal: LaneSignal<'_>, record: RecordHandle) -> LaneStatus {
        match lane {
            Lane::Acquisition => self.acquisition(signal, record),
            Lane::Search => self.effects.search(signal, record, self.history),
            Lane::Auxiliary | Lane::Window | Lane::Source => self.calculation(lane, signal, record),
            Lane::Image => self.image(signal, record),
            Lane::Bookkeeping => self.bookkeeping(signal),
        }
    }
    fn available(&mut self, _: RecordHandle) -> Option<Selection> { self.effects.offered() }
    fn search_permitted(&mut self) -> bool { self.effects.search_permitted() }
    fn alternate_search(&mut self, record: RecordHandle) -> bool {
        let rule = self.effects.alternate_search();
        rule.applies(self.effects.profile(record).selection)
    }
    fn autofocus_geometry(&mut self, record: RecordHandle) -> bool { self.effects.profile(record).geometry_on_autofocus }
    fn planning_mode(&mut self, record: RecordHandle) -> Mode { self.planned_mode(record) }
    fn cadence(&mut self, work: Work, mode: Mode) -> Cadence { self.effects.cadence(work, mode) }
    fn record_effect(&mut self, record: RecordHandle, effect: RecordEffect) { record::apply(effect, record, &mut *self.history, &mut *self.effects) }
    fn fault(&mut self) { self.effects.fault() }
    fn adjustment_pending(&mut self) -> bool { self.effects.adjustment_pending() }
}

#[cfg(saclac_qualification)]
pub mod qualification;

#[cfg(test)]
#[test]
#[allow(unsafe_code)]
fn initialize_measurement_over_nonzero_storage() {
    let mut slot = core::mem::MaybeUninit::<Measurement>::uninit();
    unsafe { slot.as_mut_ptr().write_bytes(0xa5, 1) };
    Measurement::initialize(&mut slot);
    assert_eq!(unsafe { slot.assume_init_ref() }, &Measurement::new());
}
