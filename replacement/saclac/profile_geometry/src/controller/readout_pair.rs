#![forbid(unsafe_code)]

//! The second operation: two scaled pictures taken while a shot is read out. Its starter, its
//! stop and its completion.

use super::changes::{Stage, Subscription, Work};
use super::channel::LAST_FRAME;
use super::display::{Picture, PictureBuffers};
use super::windows::ScanSide;
use super::{Lifecycle, Operation, OperationState, ProfileGeometry, Refusal, Status, Tables};
use crate::memory::Memory;
use crate::ports::{DisplayFrame, DisplayPorts, Stages, StockCode, StockData};
use crate::stock::layout::{controller as field, readout_pair, third};

const PAIR_STAGES: u32 = 0xc00;
const FIRST_PICTURE_OFFSET: u32 = 0x8700;

const fn stage(picture: Picture) -> u32 {
    match picture {
        Picture::First => 0x400,
        Picture::Second => 0x800,
    }
}

impl<M: Memory, P: DisplayPorts, T: Tables> ProfileGeometry<M, P, T> {
    /// 0xed9af0 without its third output.
    ///
    /// Intended difference: as for `start_third`, a refused step ends the start.
    pub fn start_readout_pair(&mut self, buffers: &PictureBuffers, record_kind: u8, completion: StockCode) -> Status {
        self.require_started()?;
        if !self.operation(Operation::Second).idle() {
            return Err(Refusal::WrongState);
        }
        self.enter_pair()?;
        let mut accepted = self.subscribe_stages(Subscription::Format, Stages(0x4));
        accepted &= self.subscribe_scans();
        self.set_changes(0, 0xc);
        for (work, buffer) in [(Work::PrimaryRectangles, buffers[0]), (Work::SecondaryRectangles, buffers[1]), (Work::SecondaryScan, buffers[1])] {
            if buffer.is_some() {
                self.request(work);
            } else {
                self.clear_request(work);
            }
        }
        self.request(Work::PrimaryScan);
        self.clear_changes(4, 0x1);
        self.set_changes(2, 0xce);
        self.set_changes(3, 0x3);
        self.memory.write_u8(field::RECORD_KIND, record_kind);
        self.set_operation(Operation::Second, OperationState::RUNNING);
        accepted &= self.send_format().is_ok();
        self.apply_light_source();
        self.claim_started_scan();
        self.prepare_scan_rectangles(ScanSide::Primary);
        self.prepare_scan_rectangles(ScanSide::Secondary);
        self.prepare_profile_limits();
        self.reset_pending_pair();
        self.follow_tracked_index();
        self.prepare_readout_outputs(buffers, completion);
        self.claim(Stage::Base);
        self.finish(Stage::Base);
        self.finish(Stage::Format);
        accepted &= self.send_geometry().is_ok();
        self.claim_payload_stages();
        self.claim(Stage::SecondaryPayload);
        self.update_payloads();
        accepted &= self.send_apply().is_ok();
        accepted &= self.send_enable().is_ok();
        accepted &= self.send_disable().is_ok();
        self.memory.write_u32(readout_pair::STAGES, 0);
        self.memory.write_u32(readout_pair::ENDED_STAGES, 0);
        for (picture, buffer) in Picture::ALL.into_iter().zip(buffers) {
            if accepted && buffer.is_some() {
                accepted = self.ports.start_stages(self.pipeline_channel(), Stages(stage(picture)), readout_pair::START_RECORD);
                if accepted {
                    self.memory.set_bits_u32(readout_pair::STAGES, stage(picture));
                }
            }
        }
        self.memory.write_u32(field::SELECTED, 0);
        if !accepted {
            self.abandon_readout_pair();
            self.leave_pair();
            return Err(Refusal::PipelineRefused);
        }
        self.leave_pair();
        Ok(())
    }

    fn abandon_readout_pair(&mut self) {
        let stages = Stages(self.memory.read_u32(readout_pair::STAGES));
        if stages.0 != 0 {
            self.ports.stop(self.pipeline_channel(), stages);
            self.memory.write_u32(readout_pair::STAGES, 0);
        }
        self.set_operation(Operation::Second, OperationState::IDLE);
        self.clear_completion(Operation::Second);
        self.reset_readout_pair();
    }

    /// 0xedc9b8.
    fn prepare_readout_outputs(&mut self, buffers: &PictureBuffers, completion: StockCode) {
        let record = readout_pair::START_RECORD;
        self.memory.fill(record, third::START_RECORD_BYTES, 0);
        self.memory.write_u32(record.plus(0x64), 1);
        self.memory.write_u32(record.plus(0x24), self.ports.frame_completion(Operation::Second).0);
        self.memory.write_u32(readout_pair::COMPLETION, completion.0);
        if let Some(buffer) = buffers[0] {
            self.prepare_output(Picture::First, StockData(buffer.0.wrapping_add(FIRST_PICTURE_OFFSET)));
        }
        if let Some(buffer) = buffers[1] {
            self.prepare_output(Picture::Second, buffer);
        }
    }

    /// 0xed9edc.
    pub fn stop_readout_pair_after_frame(&mut self) -> Status {
        let state = self.operation(Operation::Second);
        if self.lifecycle() != Some(Lifecycle::Started) || state.idle() {
            return Err(Refusal::AlreadyThere);
        }
        if state.running() {
            self.set_operation(Operation::Second, LAST_FRAME);
        }
        Ok(())
    }

    /// 0xed826c, which the pipeline enters once per picture. Only the last frame reaches the
    /// caller.
    pub fn complete_readout_picture(&mut self) {
        let stages = self.memory.read_u32(readout_pair::STAGES) & PAIR_STAGES;
        let pictures = if stages == PAIR_STAGES { 2 } else { 1 };
        let done = self.memory.read_u8(readout_pair::DONE_PICTURES).wrapping_add(1);
        self.memory.write_u8(readout_pair::DONE_PICTURES, done);
        if done < pictures {
            return;
        }
        self.memory.write_u8(readout_pair::DONE_PICTURES, 0);
        if self.operation(Operation::Second) != LAST_FRAME {
            return;
        }
        let _ = self.enter_pair();
        self.ports.stop(super::lifecycle::SHARED_CHANNEL, Stages(stages));
        self.memory.set_bits_u32(readout_pair::ENDED_STAGES, stages);
        if self.memory.read_u32(readout_pair::ENDED_STAGES) == self.memory.read_u32(readout_pair::STAGES) {
            self.set_operation(Operation::Second, OperationState::IDLE);
            self.memory.write_u32(field::SELECTED, 0);
            let callback = self.completion(Operation::Second);
            if callback.is_set() {
                let frame = DisplayFrame { buffer: StockData(self.memory.read_u32(readout_pair::DELIVERED)), description: readout_pair::DESCRIPTION };
                self.ports.deliver_display_frame(callback, &frame);
                self.clear_completion(Operation::Second);
            }
            self.reset_readout_pair();
        }
        self.leave_pair();
    }

    /// 0xedc818.
    fn reset_readout_pair(&mut self) {
        if self.all_quiet() {
            let _ = self.release(Stage::Base);
        }
        if self.format_quiet() {
            let _ = self.release_modes();
            let _ = self.release(Stage::QuadSelection);
            let _ = self.release(Stage::Tertiary);
            self.release_payloads();
            let _ = self.release(Stage::Format);
        }
        self.release_scan_if_quiet();
        let _ = self.send_disable();
        if self.all_idle(&[Operation::First, Operation::Second]) {
            self.unsubscribe_scans();
        }
    }
}
