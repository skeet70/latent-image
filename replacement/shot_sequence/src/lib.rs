#![no_std]
#![deny(unsafe_code)]

pub mod absorb;
pub mod boundary;
pub mod calculation;
pub mod calculation_work;
pub mod calculations_work;
pub mod capture;
pub mod capture_boundary;
pub mod capture_control;
pub mod capture_dump;
pub mod capture_stock;
pub mod classification;
pub mod dump_boundary;
pub mod exposure;
pub mod exposure_callbacks;
pub mod exposure_work;
pub mod finish;
pub mod finish_work;
pub mod grid;
pub mod grid_boundary;
pub mod grid_refresh;
pub mod jobs;
pub mod lens_return;
pub mod outcome;
pub mod pipeline;
pub mod pipeline_work;
pub mod ports;
pub mod preparation;
pub mod primary_boundary;
pub mod primary_job;
pub mod record_load;
pub mod sequence;
pub mod secondary_boundary;
pub mod secondary_job;
pub mod selection;
pub mod selection_operations;
pub mod shared;
pub mod shot_ports;
pub mod state;
pub mod state_operations;
pub mod statistics_dump;
pub mod stock;
pub mod subjects;
pub mod summary;

pub use outcome::Outcome;
pub use shot_ports::ShotPorts;

use capture::Capture;
use ports::{Ports, Signal};
use sequence::{HalfPress, Live, Steps};
use xm1_saclac_controllers::children::{ShotControl, ShotEvent, ShotTarget};
use xm1_saclac_interface::{CommandKind, Completion, RecordHandle};

/// S1 preparation, the live preparation sequence and the capture pipeline behind queue 43.
#[derive(Default)]
pub struct Shot {
    steps: Steps,
    half_press: HalfPress,
    live: Live,
    capture: Capture,
}

impl Shot {
    pub fn new() -> Self { Self::default() }

    #[allow(unsafe_code)]
    pub fn initialize(slot: &mut core::mem::MaybeUninit<Self>) {
        let _ = |value: &Self| { let Self { steps: _, half_press: _, live: _, capture: _ } = value; };
        use xm1_saclac_shared::place_field;
        unsafe {
            Steps::initialize(place_field!(slot, steps));
            HalfPress::initialize(place_field!(slot, half_press));
            Live::initialize(place_field!(slot, live));
            Capture::initialize(place_field!(slot, capture));
        }
    }

    pub fn handle(&mut self, event: ShotEvent<'_>, ports: &mut impl Ports) -> Outcome {
        match event {
            ShotEvent::Control { control, record } => self.control(control, record, ports),
            ShotEvent::Command { target, command, record } => self.command(target, command.kind, record, ports),
            ShotEvent::Completed { target, completed, record } => {
                ports.receive(completed);
                self.completed(target, completed.completion, record, ports)
            }
        }
    }

    pub fn control(&mut self, control: ShotControl, record: RecordHandle, ports: &mut impl Ports) -> Outcome {
        match control {
            ShotControl::StartS1 => self.half_press.start(record, &mut self.steps, ports),
            ShotControl::AdvanceS1 => self.half_press.advance(record, &mut self.steps, ports),
            ShotControl::InitializeCapture => self.capture.start(record, ports),
            ShotControl::StartLiveSequence => self.live.start(record, &mut self.steps, ports),
        }
    }

    pub fn command(&mut self, target: ShotTarget, command: CommandKind, record: RecordHandle, ports: &mut impl Ports) -> Outcome {
        match target {
            ShotTarget::HalfPress => self.half_press.command(command, record, &mut self.steps, ports),
            ShotTarget::Capture => self.capture.command(command, record, ports),
            ShotTarget::Live => self.live.signal(Signal::Command(command), record, &mut self.steps, ports),
        }
    }

    pub fn completed(&mut self, target: ShotTarget, completion: Completion, record: RecordHandle, ports: &mut impl Ports) -> Outcome {
        let signal = Signal::Completion(completion);
        match target {
            ShotTarget::HalfPress => self.half_press.signal(signal, record, &mut self.steps, ports),
            ShotTarget::Capture => self.capture.completed(completion, record, ports),
            ShotTarget::Live => self.live.signal(signal, record, &mut self.steps, ports),
        }
    }
}

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod capture_tests;
#[cfg(test)]
mod stock_tests;
#[cfg(test)]
mod leaf_fakes;
#[cfg(test)]
mod preparation_tests;
#[cfg(test)]
mod subjects_tests;
#[cfg(test)]
mod summary_tests;
#[cfg(test)]
mod exposure_fakes;
#[cfg(test)]
mod exposure_work_tests;
#[cfg(test)]
mod capture_fakes;
#[cfg(test)]
mod lens_return_tests;
#[cfg(test)]
mod capture_stock_tests;
#[cfg(test)]
mod calculation_work_tests;
#[cfg(test)]
mod statistics_dump_tests;
#[cfg(test)]
mod capture_control_tests;
#[cfg(test)]
mod finish_work_tests;
#[cfg(test)]
mod calculations_work_tests;
#[cfg(test)]
mod absorb_tests;
#[cfg(test)]
mod secondary_job_tests;
#[cfg(test)]
mod pipeline_work_tests;
#[cfg(test)]
mod calculation_fakes;
#[cfg(test)]
mod record_load_tests;
#[cfg(test)]
mod state_tests;
#[cfg(test)]
mod primary_job_tests;
#[cfg(test)]
mod selection_tests;
#[cfg(test)]
mod capture_dump_tests;
#[cfg(test)]
mod grid_fakes;
#[cfg(test)]
mod grid_tests;
#[cfg(test)]
mod classification_tests;
#[cfg(test)]
mod selection_operations_tests;
#[cfg(test)]
mod exposure_callbacks_tests;
#[cfg(test)]
mod shot_ports_fakes;
#[cfg(test)]
mod shot_ports_tests;
