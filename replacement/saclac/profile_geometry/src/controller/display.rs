#![forbid(unsafe_code)]

//! The first operation: the display pair, two scaled pictures of every frame. Its starter, the
//! change of its buffers, its two stops and the completion of each picture.

use super::changes::{Stage, Subscription, Work};
use super::channel::LAST_FRAME;
use super::windows::ScanSide;
use super::{Lifecycle, Operation, OperationState, ProfileGeometry, Refusal, Status, Tables};
use crate::memory::{Location, Memory};
use crate::ports::{ConfigOffset, ConfigurationHolder, DisplayFrame, DisplayPorts, Stages, StockCode, StockData};
use crate::stock::layout::{changes, controller as field, counters, display_pair, parameters, policy, status, third, work};

const FOLLOWS_TRACKING: ConfigOffset = ConfigOffset(0x3e_3a52);
const INDEX_STEPS: ConfigOffset = ConfigOffset(0x3e_3a00);
const INDEX_STEP_COUNT: u32 = 14;
/// The address bits a scan record takes.
const BUFFER_BITS: u32 = 0x3fff_fff8;
/// The record processing of profiles of kind 5.
const KIND_FIVE_PROCESSING: u32 = 3;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Picture {
    First,
    Second,
}

impl Picture {
    pub const ALL: [Self; 2] = [Self::First, Self::Second];

    const fn stage(self) -> u32 {
        match self {
            Picture::First => 0x100,
            Picture::Second => 0x200,
        }
    }

    const fn rectangles(self) -> Work {
        match self {
            Picture::First => Work::PrimaryRectangles,
            Picture::Second => Work::SecondaryRectangles,
        }
    }

    const fn output(self) -> Location {
        match self {
            Picture::First => display_pair::OUTPUTS[0],
            Picture::Second => display_pair::OUTPUTS[1],
        }
    }

    const fn start_record(self) -> Location {
        match self {
            Picture::First => display_pair::START_RECORDS[0],
            Picture::Second => display_pair::START_RECORDS[1],
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum GeometrySent {
    BeforePayloads,
    AfterPayloads,
}

/// The buffers of the pair, first and second picture; `None` leaves a picture out.
pub type PictureBuffers = [Option<StockData>; 2];

impl<M: Memory, P: DisplayPorts, T: Tables> ProfileGeometry<M, P, T> {
    /// Also entered from a frame's interrupt (0xedc87c).
    pub(crate) fn enter_pair(&mut self) -> Status {
        if self.memory.read_u32(field::CHANNEL_HELD) != 0 {
            return Err(Refusal::WrongState);
        }
        self.memory.write_u32(field::CHANNEL_HELD, 1);
        Ok(())
    }

    /// 0xedc8b8.
    pub(crate) fn leave_pair(&mut self) {
        if self.memory.read_u32(field::CHANNEL_HELD) == 1 {
            self.memory.write_u32(field::CHANNEL_HELD, 0);
        }
    }

    /// 0xee333c.
    pub(crate) fn subscribe_scans(&mut self) -> bool {
        let wanted = [(Subscription::PrimaryScan, 0x8), (Subscription::SecondaryScan, 0x10)].map(|(scan, stage)| (scan, stage, self.subscription_word(scan) == 0));
        let stages = wanted.iter().filter(|(_, _, missing)| *missing).fold(0, |stages, (_, stage, _)| stages | stage);
        if stages == 0 {
            return true;
        }
        if !self.ports.acquire(super::lifecycle::SHARED_CHANNEL, Stages(stages)) {
            return false;
        }
        for (scan, _, missing) in wanted {
            if missing {
                self.subscribe(scan, true);
            }
        }
        true
    }

    fn request_rectangles_for(&mut self, buffers: &PictureBuffers) {
        for (picture, buffer) in Picture::ALL.into_iter().zip(buffers) {
            if buffer.is_some() {
                self.request(picture.rectangles());
            }
        }
    }

    /// 0xee6230.
    pub(crate) fn apply_light_source(&mut self) {
        let triplet = [0, 2, 4].map(|offset| self.memory.read_u16(status::TRIPLET.plus(offset)));
        let adjusted = self.adjust_triplet(triplet, self.memory.read_i16(parameters::LIMIT));
        for (at, value) in work::WHITE_BALANCE.into_iter().zip(adjusted) {
            self.memory.write_u16(at, value);
        }
        self.set_diagnostic_white_balance(adjusted);
    }

    /// 0xee54fc, 0xee559c.
    pub(crate) fn claim_started_scan(&mut self) {
        if !self.scan_claimed() {
            let (at, bit) = changes::SCAN_CLAIM;
            self.memory.set_bits_u8(at, bit);
            self.subscribe(Subscription::ScanConfiguration, true);
        }
        if self.requested(Work::ScanConfiguration) {
            self.build_started_scan();
            self.clear_request(Work::ScanConfiguration);
        }
    }

    /// 0xedd120.
    fn build_started_scan(&mut self) {
        let scan = policy::SCAN;
        self.ports.clear_scan(scan);
        self.ports.default_scan(scan);
        let processing = self.fill_scan(scan);
        let kind_zero = self.profiles.entry(self.current_profile()).kind.0 == 0;
        let first_stage = match self.memory.read_u32(status::OUTPUT_MODE) {
            0 if kind_zero => 17,
            0 => 15,
            _ if processing.kind == KIND_FIVE_PROCESSING => 15,
            _ => 16,
        };
        self.ports.choose_scan_stages(scan, first_stage);
        self.ports.compile_scan(scan, policy::CONFIGURATION);
        let kind = self.output_kind();
        self.ports.set_output_kind(policy::CONFIGURATION, kind);
        self.apply_operation_callbacks();
        self.ports.take_scan_hardware(ConfigurationHolder(self.memory.read_u32(policy::HOLDER)));
        let stages = Stages(self.memory.read_u32(policy::RESTORED_STAGES));
        self.ports.attach_scan_configuration(policy::CONFIGURATION, stages);
        self.ports.restore_stages(policy::CONFIGURATION, stages);
        self.memory.write_u32(policy::RESTORED_STAGES, 0);
    }

    pub(crate) fn follow_tracked_index(&mut self) {
        let index = self.memory.read_u32(status::TRACKED_INDEX);
        for at in [counters::INDEX, counters::FRAME_INDEX, display_pair::SHOWN_INDEX] {
            self.memory.write_u32(at, index);
        }
        self.memory.write_u32(counters::TRACKING, 0);
        self.claim(Stage::PrimaryScan);
        self.claim(Stage::SecondaryScan);
        self.update_primary_scan_geometry();
        self.update_secondary_scan_geometry();
        if self.ports.byte(FOLLOWS_TRACKING) == 1 {
            self.memory.write_u32(counters::TRACKING, 1);
        }
    }

    pub(crate) fn claim_payload_stages(&mut self) {
        if !self.claimed(Stage::FirstMode) && !self.claimed(Stage::SecondMode) {
            self.claim(Stage::FirstMode);
            self.claim(Stage::SecondMode);
            self.update_modes();
        }
        if !self.claimed(Stage::QuadSelection) {
            self.claim(Stage::QuadSelection);
            self.select_quad();
        }
        if !self.claimed(Stage::Tertiary) {
            self.claim(Stage::Tertiary);
            self.update_tertiary();
        }
    }

    /// 0xed9040.
    ///
    /// Intended difference: as for `start_third`, a refused step ends the start.
    pub fn start_display(&mut self, buffers: &PictureBuffers, completion: StockCode) -> Status {
        self.require_display_idle()?;
        self.enter_pair()?;
        let accepted = self.send_pair(buffers, completion, GeometrySent::BeforePayloads) && self.start_pictures(buffers.map(|buffer| buffer.is_some()));
        self.settle_display(accepted)
    }

    /// 0xed9864. Stock takes the remainder geometry from a table whose 36 rows are 0 (0xef6668).
    pub fn begin_display(&mut self, buffers: &PictureBuffers, completion: StockCode, scan_option: u32) -> Status {
        self.memory.write_u32(field::REMAINDER_GEOMETRY, 0);
        self.memory.write_u32(field::SCAN_OPTION, scan_option);
        self.start_display(buffers, completion)
    }

    /// 0xed95cc: all of `start_display` but the start of the pictures.
    pub fn prepare_display(&mut self, buffers: &PictureBuffers, completion: StockCode) -> Status {
        self.require_display_idle()?;
        self.enter_pair()?;
        let accepted = self.send_pair(buffers, completion, GeometrySent::AfterPayloads);
        self.settle_display(accepted)
    }

    /// 0xed98d4.
    ///
    /// Intended difference: a refused picture ends the operation.
    pub fn start_prepared_display(&mut self) -> Status {
        self.enter_pair()?;
        let present = Picture::ALL.map(|picture| self.memory.read_u32(picture.output().plus(0x10)) != 0);
        let accepted = self.start_pictures(present);
        if !accepted {
            self.abandon_display();
        }
        self.leave_pair();
        if accepted { Ok(()) } else { Err(Refusal::PipelineRefused) }
    }

    fn require_display_idle(&self) -> Status {
        self.require_started()?;
        if self.operation(Operation::First).idle() { Ok(()) } else { Err(Refusal::WrongState) }
    }

    fn settle_display(&mut self, accepted: bool) -> Status {
        if accepted {
            self.set_operation(Operation::First, OperationState::RUNNING);
        } else {
            self.abandon_display();
        }
        self.leave_pair();
        if accepted { Ok(()) } else { Err(Refusal::PipelineRefused) }
    }

    fn start_pictures(&mut self, present: [bool; 2]) -> bool {
        self.memory.write_u32(field::FIRST_STAGES, 0);
        self.memory.write_u32(display_pair::DONE_STAGES, 0);
        for (picture, present) in Picture::ALL.into_iter().zip(present) {
            if present {
                if !self.ports.start_stages(self.pipeline_channel(), Stages(picture.stage()), picture.start_record()) {
                    return false;
                }
                self.memory.set_bits_u32(field::FIRST_STAGES, picture.stage());
            }
        }
        self.memory.write_u32(field::SELECTED, 0);
        true
    }

    fn send_pair(&mut self, buffers: &PictureBuffers, completion: StockCode, geometry: GeometrySent) -> bool {
        let mut accepted = self.subscribe_output();
        accepted &= self.subscribe_stages(Subscription::Format, Stages(0x4));
        accepted &= self.subscribe_scans();
        self.set_changes(0, 0xc);
        self.request_rectangles_for(buffers);
        self.set_changes(2, 0xfe);
        self.set_changes(3, 0x3);
        self.set_changes(4, 0x18);
        self.clear_changes(4, 0x1);
        self.clear_request(Work::Output);
        accepted &= self.send_format().is_ok();
        self.apply_light_source();
        self.claim_started_scan();
        self.prepare_scan_rectangles(ScanSide::Primary);
        self.prepare_scan_rectangles(ScanSide::Secondary);
        self.prepare_profile_limits();
        self.reset_pending_pair();
        self.follow_tracked_index();
        self.claim(Stage::Format);
        self.claim(Stage::Base);
        self.finish(Stage::Base);
        self.finish(Stage::Format);
        self.prepare_outputs(buffers, completion);
        if geometry == GeometrySent::BeforePayloads {
            accepted &= self.send_geometry().is_ok();
        }
        self.claim_payload_stages();
        self.claim(Stage::PrimaryPayload);
        self.claim(Stage::SecondaryPayload);
        self.update_payloads();
        if geometry == GeometrySent::AfterPayloads {
            accepted &= self.send_geometry().is_ok();
        }
        accepted &= self.send_apply().is_ok();
        accepted &= self.send_enable().is_ok();
        accepted &= self.send_disable().is_ok();
        self.memory.fill(third::changes::byte(0), 12, 0);
        accepted
    }

    fn abandon_display(&mut self) {
        let stages = Stages(self.memory.read_u32(field::FIRST_STAGES));
        if stages.0 != 0 {
            self.ports.stop(self.pipeline_channel(), stages);
            self.memory.write_u32(field::FIRST_STAGES, 0);
        }
        self.set_operation(Operation::First, OperationState::IDLE);
        self.memory.write_u32(field::SELECTED, 0);
        self.clear_completion(Operation::First);
        self.reset_pair();
    }

    /// 0xedc8f0.
    fn prepare_outputs(&mut self, buffers: &PictureBuffers, completion: StockCode) {
        let record = display_pair::COMMON_RECORD;
        self.memory.fill(record, third::START_RECORD_BYTES, 0);
        self.memory.write_u8(display_pair::FIELD_COUNT, 0);
        self.memory.write_u32(record.plus(0x64), 1);
        self.memory.write_u32(display_pair::COMPLETION, completion.0);
        for picture in Picture::ALL {
            let entry = self.ports.picture_completion(picture);
            self.memory.write_u32(picture.start_record().plus(0x24), entry.0);
        }
        for (picture, buffer) in Picture::ALL.into_iter().zip(buffers) {
            if let Some(buffer) = buffer {
                self.prepare_output(picture, *buffer);
            }
        }
    }

    pub(crate) fn prepare_output(&mut self, picture: Picture, buffer: StockData) {
        let output = picture.output();
        self.memory.write_u32(output.plus(0x8), 0);
        self.memory.write_u32(output, 0);
        self.memory.write_u16(output.plus(0x4), 0);
        self.memory.write_u32(output.plus(0x10), buffer.0 & BUFFER_BITS);
        self.memory.write_u8(output.plus(0x18), 15);
        self.memory.write_u8(output.plus(0x19), 0);
    }

    /// The buffers of the next frame (0xed9378).
    pub fn change_display(&mut self, buffers: &PictureBuffers) -> Status {
        self.require_started()?;
        if self.operation(Operation::First).idle() {
            return Err(Refusal::WrongState);
        }
        self.enter_pair()?;
        self.request_rectangles_for(buffers);
        self.prepare_scan_rectangles(ScanSide::Primary);
        self.prepare_scan_rectangles(ScanSide::Secondary);
        for (picture, buffer) in Picture::ALL.into_iter().zip(buffers) {
            if let Some(buffer) = buffer {
                self.memory.write_u32(picture.output().plus(0x10), buffer.0 & BUFFER_BITS);
            }
        }
        let _ = self.send_geometry();
        self.leave_pair();
        Ok(())
    }

    /// 0xed9474.
    pub fn stop_display_after_frame(&mut self) -> Status {
        let state = self.operation(Operation::First);
        if self.lifecycle() != Some(Lifecycle::Started) || state.idle() {
            return Err(Refusal::AlreadyThere);
        }
        if !state.running() {
            return Err(Refusal::WrongState);
        }
        self.set_operation(Operation::First, LAST_FRAME);
        Ok(())
    }

    /// 0xed9514.
    pub fn stop_display(&mut self) -> Status {
        if self.lifecycle() != Some(Lifecycle::Started) || self.operation(Operation::First).idle() {
            return Err(Refusal::AlreadyThere);
        }
        self.enter_pair()?;
        let _ = self.finish_first();
        self.reset_pair();
        self.leave_pair();
        Ok(())
    }

    /// 0xed94f4. The scan option is cleared even when the stop is refused.
    pub fn stop_scanned_display_after_frame(&mut self) -> Status {
        self.memory.write_u32(field::SCAN_OPTION, 0);
        self.stop_display_after_frame()
    }

    /// 0xed9594. The scan option is cleared even when the stop is refused.
    pub fn stop_scanned_display(&mut self) -> Status {
        self.memory.write_u32(field::SCAN_OPTION, 0);
        self.stop_display()
    }

    /// 0xed848c, 0xed844c, which the pipeline enters when `picture` of a frame is in memory.
    pub fn complete_picture(&mut self, picture: Picture) {
        let done = self.memory.read_u32(display_pair::DONE_STAGES) | picture.stage();
        self.memory.write_u32(display_pair::DONE_STAGES, done);
        if done == self.memory.read_u32(field::FIRST_STAGES) {
            self.memory.write_u32(display_pair::DONE_STAGES, 0);
            self.complete_display_frame();
        }
    }

    /// 0xed8368.
    fn complete_display_frame(&mut self) {
        let index = self.memory.read_u32(counters::FRAME_INDEX);
        self.memory.write_u32(display_pair::SHOWN_INDEX, index);
        if self.operation(Operation::First) != LAST_FRAME {
            self.deliver_display_frame();
            return;
        }
        self.memory.write_u16(display_pair::ENDED_CLEARED, 0);
        let _ = self.enter_pair();
        let stages = Stages(self.memory.read_u32(field::FIRST_STAGES));
        self.ports.stop(super::lifecycle::SHARED_CHANNEL, stages);
        self.set_operation(Operation::First, OperationState::IDLE);
        self.memory.write_u32(field::SELECTED, 0);
        self.reset_pair();
        if self.deliver_display_frame() {
            self.clear_completion(Operation::First);
        }
        self.leave_pair();
    }

    fn deliver_display_frame(&mut self) -> bool {
        let callback = self.completion(Operation::First);
        if callback.is_set() {
            let frame = DisplayFrame { buffer: StockData(self.memory.read_u32(display_pair::DELIVERED)), description: display_pair::DESCRIPTION };
            self.ports.deliver_display_frame(callback, &frame);
        }
        callback.is_set()
    }

    /// 0xedc780.
    fn reset_pair(&mut self) {
        let scans_idle = self.all_idle(&[Operation::First, Operation::Second]);
        if self.all_quiet() {
            let _ = self.release(Stage::Base);
        }
        if self.format_quiet() {
            let _ = self.release_modes();
            let _ = self.release(Stage::QuadSelection);
            self.release_payloads();
            let _ = self.release(Stage::Tertiary);
            let _ = self.release(Stage::Format);
        }
        if scans_idle {
            let _ = self.release(Stage::PrimaryScan);
            let _ = self.release(Stage::SecondaryScan);
        }
        self.release_scan_if_quiet();
        let _ = self.send_disable();
        if self.primary_quiet() {
            self.unsubscribe(Subscription::Output);
        }
        if self.first_quiet() {
            self.unsubscribe(Subscription::Format);
        }
        if scans_idle {
            self.unsubscribe_scans();
        }
    }

    /// 0xedd988.
    fn index_step(&mut self, scale: u32) -> u32 {
        (0..INDEX_STEP_COUNT).find(|&step| scale <= self.ports.byte(ConfigOffset(INDEX_STEPS.0 + step)) as u32).unwrap_or(INDEX_STEP_COUNT)
    }

    /// 0xedb51c.
    pub fn arm_tracking(&mut self, snapshot: &mut crate::stock::StatusSnapshot, held: bool) {
        snapshot.set_tracking_armed(1);
        snapshot.set_tracking_held(held as u32);
        snapshot.set_scan_profile(self.memory.read_u32(parameters::PROFILE));
        let step = self.index_step(self.memory.read_u32(parameters::INDEX_SCALE));
        snapshot.set_tracked_index(step);
    }

    /// 0xedb590.
    pub fn sensor_mode(&self) -> crate::profile::ProfileHandle { self.current_profile() }

    /// Lines, then samples of the second picture's scan (0xed95b4).
    pub fn second_scan_size(&self) -> [u32; 2] {
        let pair = policy::SCAN_PAIRS[1];
        [self.memory.read_u32(pair), self.memory.read_u32(pair.plus(4))]
    }

    /// 0xed8bac.
    pub fn set_selection(&mut self, record: &[u8; crate::stock::layout::cleared::SELECTION as usize]) {
        self.memory.write_bytes(crate::stock::layout::selection::BLOCK, record);
    }
}
