#![forbid(unsafe_code)]

//! The primary operation, which writes the sensor's raw frame to memory: its starter, its stop
//! and the completion each frame enters.

use super::changes::{Stage, Subscription, Work};
use super::channel::LAST_FRAME;
use super::{Lifecycle, Operation, OperationState, ProfileGeometry, Refusal, Status, Tables};
use crate::memory::{Location, Memory};
use crate::ports::{ConfigOffset, PrimaryFrame, PrimaryPorts, Stages, StockCode, StockData};
use crate::stock::layout::{controller as field, primary, third};

const PRIMARY_STAGE: Stages = Stages(0x80);
/// No owned step enters this state.
const STOP_PENDING: OperationState = OperationState(2);
const UNLIMITED: u32 = u32::MAX;
/// The sample format that packs two samples into three bytes.
const PACKED_FORMAT: u32 = 1;
const BYPASS_SETTING: ConfigOffset = ConfigOffset(39114);
const CONFIGURED_EXPONENT: ConfigOffset = ConfigOffset(39115);

/// How the raw frame is cropped and how many frames are written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CropMode(pub u32);

/// A raw frame's destination, crop and format, in the layout stock keeps them in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RawRequest(pub [u8; 56]);

impl RawRequest {
    const RECORD_KIND: usize = 48;

    fn word(&self, index: usize) -> u32 {
        let (words, _) = self.0.as_chunks::<4>();
        words.get(index).map_or(0, |bytes| u32::from_le_bytes(*bytes))
    }

    fn buffers(&self) -> [u32; 2] { [self.word(0), self.word(1)] }

    fn scale_mode(&self) -> u32 { self.word(11) }
}

impl<M: Memory, P: PrimaryPorts, T: Tables> ProfileGeometry<M, P, T> {
    fn copy_word(&mut self, from: Location, to: Location) {
        let value = self.memory.read_u32(from);
        self.memory.write_u32(to, value);
    }

    /// 0xedb630.
    ///
    /// Intended difference: as for `start_third`, a refused step ends the start.
    pub fn start_primary(&mut self, mode: CropMode, request: &RawRequest, completion: StockCode) -> Status {
        self.require_started()?;
        if !self.operation(Operation::Primary).idle() {
            return Err(Refusal::WrongState);
        }
        let mut accepted = self.subscribe_output();
        self.memory.write_u32(field::PRIMARY_FLAG, 0);
        self.set_changes(0, 0x0b);
        self.clear_changes(0, 0x04);
        self.set_changes(2, 0x08);
        self.clear_changes(2, 0xf6);
        self.clear_changes(3, 0x03);
        self.memory.write_u32(field::CROP_MODE, mode.0);
        self.memory.write_bytes(primary::REQUEST, &request.0);
        self.memory.write_u8(field::RECORD_KIND, request.0[RawRequest::RECORD_KIND]);
        self.memory.write_u32(primary::RECORD_FORMAT, primary::RAW_RECORD);
        self.clear_request(Work::Output);
        let _ = self.prepare_crop(mode.0);
        self.prepare_profile_limits();
        self.claim(Stage::Base);
        self.finish(Stage::Base);
        accepted &= self.send_geometry().is_ok();
        accepted &= self.send_apply().is_ok();
        accepted &= self.send_enable().is_ok();
        accepted &= self.send_disable().is_ok();
        self.memory.fill(third::changes::byte(0), 12, 0);
        if accepted {
            self.write_primary_record(mode, request);
            accepted = self.ports.start_stages(self.pipeline_channel(), PRIMARY_STAGE, primary::START_RECORD);
        }
        if !accepted {
            self.ports.stop(self.pipeline_channel(), PRIMARY_STAGE);
            self.reset_primary();
            return Err(Refusal::PipelineRefused);
        }
        self.memory.write_u32(primary::COMPLETION, completion.0);
        self.copy_word(primary::BUFFER, primary::FILLING);
        self.copy_word(primary::NEXT_BUFFER, primary::FOLLOWING);
        self.set_operation(Operation::Primary, OperationState::RUNNING);
        Ok(())
    }

    fn write_primary_record(&mut self, mode: CropMode, request: &RawRequest) {
        let profile = self.current_profile();
        let setting = if mode.0 == 1 { self.ports.byte(BYPASS_SETTING) } else { 0 };
        self.memory.write_u16(primary::TRANSFER_SETTING, setting as u16);
        self.memory.write_u32(primary::BYPASS, (setting != 0) as u32);
        self.memory.write_u32(primary::FRAME_COMPLETION, self.ports.frame_completion(Operation::Primary).0);
        self.memory.write_u32(primary::RECORD_KIND, 2);
        self.memory.write_u32(primary::RECORD_CLEARED, 0);
        let exponent = match request.scale_mode() {
            1 => self.ports.byte(CONFIGURED_EXPONENT) as u32,
            2 => 4,
            _ => 3,
        };
        self.memory.write_u32(primary::EXPONENT, exponent);
        let magnification = match self.profiles.magnification_index(profile) {
            index @ 0..=6 => 6 - index as u32,
            _ => 4,
        };
        self.memory.write_u32(primary::MAGNIFICATION, magnification);
        self.memory.write_u32(primary::GRADE, 0);
        self.write_frame_layout(mode, request.buffers(), exponent);
    }

    /// 0xee0f4c.
    fn write_frame_layout(&mut self, mode: CropMode, [first, second]: [u32; 2], exponent: u32) {
        let packed = self.memory.read_u32(field::crop::FORMAT) == PACKED_FORMAT;
        self.memory.write_u32(primary::START_RECORD, packed as u32);
        let half_bytes = if packed { 3 } else { 4 };
        let samples = self.memory.read_u32(field::crop::HEIGHT);
        let lines = self.memory.read_u32(field::crop::WIDTH);
        let line_bytes = samples.wrapping_mul(half_bytes) >> 1;
        let frame_bytes = lines.wrapping_mul(line_bytes);
        let gap = self.memory.read_u32(primary::LINE_STRIDE).wrapping_sub(line_bytes);
        self.memory.write_u32(primary::BUFFER, first);
        for at in [primary::BUFFER_BYTES, primary::NEXT_BUFFER_BYTES, primary::FRAME_BYTES] {
            self.memory.write_u32(at, frame_bytes);
        }
        for at in [primary::LINE_GAP, primary::NEXT_LINE_GAP] {
            self.memory.write_u32(at, gap);
        }
        self.memory.write_u32(primary::NEXT_EXPONENT, exponent);
        let (next, frames) = match mode.0 {
            2 | 4 => (first, 1),
            3 | 5 => {
                let [columns, rows] = primary::BLOCKS.map(|at| self.memory.read_u8(at) as u32);
                (second, columns * rows)
            }
            _ => (second, UNLIMITED),
        };
        self.memory.write_u32(primary::NEXT_BUFFER, next);
        self.memory.write_u32(primary::FRAMES_LEFT, frames);
        for [lines_at, samples_at] in [primary::SIZE, primary::NEXT_SIZE] {
            self.memory.write_u32(lines_at, lines);
            self.memory.write_u32(samples_at, samples);
        }
    }

    /// 0xed8d20.
    pub fn stop_primary_after_frame(&mut self) -> Status {
        let state = self.operation(Operation::Primary);
        if self.lifecycle() != Some(Lifecycle::Started) || state.idle() {
            return Err(Refusal::AlreadyThere);
        }
        match state {
            OperationState::RUNNING => self.set_operation(Operation::Primary, LAST_FRAME),
            OperationState::STOPPING | STOP_PENDING => self.reset_primary(),
            LAST_FRAME => {}
            _ => return Err(Refusal::WrongState),
        }
        Ok(())
    }

    /// 0xed84cc, which the pipeline enters when a raw frame is in memory.
    pub fn complete_primary_frame(&mut self) {
        if self.memory.read_u32(field::PRIMARY_COMPLETIONS) == 0 {
            return;
        }
        let left = self.memory.read_u32(primary::FRAMES_LEFT);
        if left != UNLIMITED {
            self.memory.write_u32(primary::FRAMES_LEFT, left.wrapping_sub(1));
        }
        let channel = self.pipeline_channel();
        if self.operation(Operation::Primary) == LAST_FRAME {
            self.deliver_primary_frame();
            self.ports.stop(channel, PRIMARY_STAGE);
            let critical = self.ports.enter_critical();
            self.reset_primary();
            self.ports.leave_critical(critical);
            return;
        }
        let buffer = StockData(self.memory.read_u32(primary::NEXT_BUFFER));
        let bytes = self.memory.read_u32(primary::NEXT_BUFFER_BYTES);
        self.ports.point_raw_frame(channel, buffer, bytes, primary::START_RECORD);
        self.deliver_primary_frame();
        self.copy_word(primary::FOLLOWING, primary::FILLING);
        for (from, to) in primary::NEXT_SIZE.into_iter().zip(primary::SIZE) {
            self.copy_word(from, to);
        }
    }

    fn deliver_primary_frame(&mut self) {
        let callback = StockCode(self.memory.read_u32(primary::COMPLETION));
        if callback.is_set() {
            let frame = PrimaryFrame {
                buffer: StockData(self.memory.read_u32(primary::FILLING)),
                size: primary::SIZE[0],
                phase: field::crop::PHASE[0],
                top_excess: self.memory.read_u32(field::crop::TOP_EXCESS),
            };
            self.ports.deliver_primary_frame(callback, &frame);
        }
    }

    /// 0xee0e50.
    fn reset_primary(&mut self) {
        self.memory.write_u32(primary::COMPLETION, 0);
        self.set_operation(Operation::Primary, OperationState::IDLE);
        if self.all_quiet() {
            let _ = self.release(Stage::Base);
        }
        if self.format_quiet() {
            let _ = self.release_modes();
            let _ = self.release(Stage::QuadSelection);
            self.release_payloads();
            let _ = self.release(Stage::Format);
        }
        let _ = self.send_disable();
        if self.primary_quiet() {
            self.unsubscribe(Subscription::Output);
        }
        if self.first_quiet() {
            self.unsubscribe(Subscription::Format);
        }
    }
}
