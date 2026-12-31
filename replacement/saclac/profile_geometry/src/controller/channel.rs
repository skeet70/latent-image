#![forbid(unsafe_code)]

//! The third operation: rectangle statistics of every frame through the pipeline's shared
//! channel. Its starter, its update, its two stops and the completion each frame enters.

use core::num::NonZeroU32;

use super::changes::{Mask, Stage, Subscription, Work};
use super::frame::{Bank, STAGE_REGIONS};
use super::queries::{ExtendedRequest, FixedWindow, FixedWindows, TrackDirection, Tracking};
use super::{Lifecycle, Operation, OperationState, ProfileGeometry, Refusal, Status, Tables};
use crate::memory::Memory;
use crate::ports::{
    ChannelPorts, ConfigOffset, PairRatio, PolicySetting, ScanObject, ScanSetting, SensorAlignment, Stages, StatisticsDestinations, StockCode, StockData,
    ThirdFrame,
};
use crate::profile::ProfileHandle;
use crate::stock::layout::{changes, controller as field, parameters, requests, status, third, STATISTICS_BANKS};

const LAST_PROFILE: u32 = 35;
const CHANNEL_STAGES: Stages = Stages(0x3f);
/// The operation stops with the frame that is running.
pub(crate) const LAST_FRAME: OperationState = OperationState(3);
/// The frames after a start before the quad selection is due.
const SETTLING_FRAMES: u8 = 3;
const FILTER_COUNT_LIMIT: ConfigOffset = ConfigOffset(37973);
const WEIGHT_SELECTOR: ConfigOffset = ConfigOffset(37482);

/// The parts of a third operation, as its caller's word names them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Parts(pub u32);

impl Parts {
    pub const EXTENDED: u32 = 0x1;
    pub const COMPACT: u32 = 0x2;
    pub const RECTANGLE_SET: u32 = 0x1c;
    pub const RECORD: u32 = 0x20;
    pub const FIXED: u32 = 0x40;
    /// Needs `EXTENDED` too.
    pub const TRACKED: u32 = 0x80;

    const fn any(self, bits: u32) -> bool { self.0 & bits != 0 }

    const fn all(self, bits: u32) -> bool { self.0 & bits == bits }
}

/// The records a caller hands over, in the layout stock keeps them in.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ThirdRecords<'a> {
    pub compact: Option<&'a [u8; 10]>,
    pub extended: Option<&'a [u8; 68]>,
    pub record: Option<&'a [u8; 24]>,
    pub fixed: Option<&'a [u8; 164]>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Settling {
    Counting,
    Settled,
}

impl Settling {
    const fn word(self) -> u32 {
        match self {
            Settling::Counting => 1,
            Settling::Settled => 2,
        }
    }
}

/// The configuration block of one coefficient set of the channel's filter (0xedeec0).
const fn filter_block(set: u8) -> u32 {
    match set {
        1 => 0x934d,
        2 => 0x938c,
        3 => 0x93cb,
        _ => 0x930e,
    }
}

/// The two selectors of a filter mode (0xedf68c).
const fn filter_selectors(mode: u32) -> [u32; 2] {
    match mode {
        1 => [1, 1],
        2 => [1, 2],
        3 => [1, 3],
        4 => [1, 4],
        5 => [1, 5],
        6 => [2, 0],
        7 => [3, 0],
        _ => [0, 0],
    }
}

impl<M: Memory, P: ChannelPorts, T: Tables> ProfileGeometry<M, P, T> {
    /// 0xee0358.
    fn enter_change(&mut self) -> Status {
        if self.memory.read_u32(third::CHANGING) != 0 {
            return Err(Refusal::WrongState);
        }
        self.memory.write_u32(third::CHANGING, 1);
        Ok(())
    }

    /// 0xee0394.
    fn leave_change(&mut self) {
        if self.memory.read_u32(third::CHANGING) == 1 {
            self.memory.write_u32(third::CHANGING, 0);
        }
    }

    pub(crate) fn require_started(&self) -> Status {
        if self.memory.read_u32(parameters::PROFILE) > LAST_PROFILE {
            Err(Refusal::BadArgument)
        } else if self.lifecycle() != Some(Lifecycle::Started) {
            Err(Refusal::WrongState)
        } else {
            Ok(())
        }
    }

    pub(crate) fn set_changes(&mut self, byte: u16, bits: u8) { self.memory.set_bits_u8(third::changes::byte(byte), bits) }

    pub(crate) fn clear_changes(&mut self, byte: u16, bits: u8) { self.memory.clear_bits_u8(third::changes::byte(byte), bits) }

    pub(crate) fn subscribe(&mut self, subscription: Subscription, wanted: bool) {
        self.memory.write_u32(requests::subscription(subscription), wanted as u32);
    }

    /// 0xee2c0c.
    pub(crate) fn subscribe_output(&mut self) -> bool {
        if self.subscription_word(Subscription::Output) != 0 {
            return true;
        }
        if !self.ports.acquire(super::lifecycle::SHARED_CHANNEL, Stages(0x1)) {
            return false;
        }
        self.subscribe(Subscription::Output, true);
        self.send_apply().is_ok()
    }

    /// 0xee2cd8, 0xee2ecc.
    pub(crate) fn subscribe_stages(&mut self, subscription: Subscription, stages: Stages) -> bool {
        if self.subscription_word(subscription) != 0 {
            return true;
        }
        let acquired = self.ports.acquire(super::lifecycle::SHARED_CHANNEL, stages);
        if acquired {
            self.subscribe(subscription, true);
        }
        acquired
    }

    pub(crate) fn claim(&mut self, stage: Stage) {
        let (at, bit) = changes::claim(stage);
        self.memory.set_bits_u8(at, bit);
    }

    fn store_records(&mut self, records: &ThirdRecords) {
        if let Some(compact) = records.compact {
            self.memory.write_bytes(field::grids::COMPACT, compact);
        }
        if let Some(extended) = records.extended {
            self.memory.write_bytes(field::grids::EXTENDED, extended);
        }
        if let Some(record) = records.record {
            self.memory.write_bytes(field::grids::RECORD, record);
        }
        if let Some(fixed) = records.fixed {
            self.memory.write_bytes(third::FIXED, fixed);
        }
    }

    /// 0xed9f54. `payloads` also claims the primary and secondary payload.
    ///
    /// Intended difference: after a refused step stock starts the channel and reports success;
    /// here nothing is left running.
    pub fn start_third(&mut self, parts: Parts, payloads: bool, records: &ThirdRecords, completion: StockCode) -> Status {
        self.require_started()?;
        if !self.operation(Operation::Third).idle() {
            return Err(Refusal::WrongState);
        }
        if parts.0 == 0 {
            return Err(Refusal::PipelineRefused);
        }
        self.enter_change()?;
        let formatted = parts.any(!Parts::RECTANGLE_SET);
        let mut accepted = self.subscribe_output();
        if formatted {
            accepted &= self.subscribe_stages(Subscription::Format, Stages(0x4));
        }
        accepted &= self.subscribe_stages(Subscription::Fourth, Stages(0x2));
        self.set_changes(8, 0xde);
        if self.all_idle(&[Operation::First, Operation::Second]) {
            self.set_changes(0, 0xc);
        }
        self.subscribe(Subscription::Grouped(6), parts.any(Parts::COMPACT));
        self.subscribe(Subscription::Grouped(7), parts.any(Parts::EXTENDED));
        if parts.any(Parts::EXTENDED) {
            self.set_changes(8, 0x20);
        }
        self.subscribe(Subscription::Grouped(8), parts.any(Parts::RECORD));
        if parts.any(Parts::RECORD) {
            self.set_changes(9, 0x2);
        }
        for index in 9..=11 {
            self.subscribe(Subscription::Grouped(index), parts.any(Parts::RECTANGLE_SET));
        }
        self.subscribe(Subscription::Grouped(12), parts.any(Parts::FIXED));
        self.subscribe(Subscription::Grouped(13), parts.all(Parts::TRACKED | Parts::EXTENDED));
        self.store_records(records);
        if !formatted {
            self.clear_request(Work::PendingPair);
        }
        self.prepare_profile_limits();
        self.reset_pending_pair();
        self.prepare_compact_rectangles();
        self.prepare_extended_rectangles();
        self.prepare_rectangle_set();
        self.prepare_record_rectangles();
        self.prepare_fixed_windows();
        self.prepare_tracked_windows();
        let started = self.start_channel(payloads, formatted, accepted);
        self.memory.fill(third::changes::byte(0), 12, 0);
        if !started {
            let _ = self.finish_channel();
            self.leave_change();
            return Err(Refusal::PipelineRefused);
        }
        self.leave_change();
        self.memory.write_u32(third::COMPLETION, completion.0);
        self.set_operation(Operation::Third, OperationState::RUNNING);
        Ok(())
    }

    /// 0xeda1f4. `tracked` says that the tracked windows follow a new extended record.
    pub fn update_third(&mut self, tracked: bool, records: &ThirdRecords) -> Status {
        self.require_started()?;
        if self.operation(Operation::Third).idle() {
            return Err(Refusal::WrongState);
        }
        self.enter_change()?;
        self.store_records(records);
        if records.compact.is_some() {
            self.set_changes(8, 0x4);
            self.prepare_compact_rectangles();
        }
        if records.extended.is_some() {
            self.set_changes(8, if tracked { 0x2a } else { 0x22 });
            self.prepare_extended_rectangles();
            self.prepare_tracked_windows();
        }
        if records.record.is_some() {
            self.set_changes(8, 0x80);
            self.set_changes(9, 0x2);
            self.prepare_record_rectangles();
        }
        if records.fixed.is_some() {
            self.set_changes(8, 0x10);
            self.prepare_fixed_windows();
        }
        self.update_filter();
        self.update_filter_count();
        if *records != ThirdRecords::default() {
            let _ = self.send_geometry();
        }
        self.leave_change();
        Ok(())
    }

    /// 0xeda3c8.
    pub fn stop_third_after_frame(&mut self) -> Status {
        let state = self.operation(Operation::Third);
        if self.lifecycle() != Some(Lifecycle::Started) || state.idle() {
            return Err(Refusal::AlreadyThere);
        }
        if !state.running() {
            return Err(Refusal::WrongState);
        }
        self.set_operation(Operation::Third, LAST_FRAME);
        Ok(())
    }

    /// 0xeda448.
    pub fn stop_third(&mut self) -> Status {
        let state = self.operation(Operation::Third);
        if self.lifecycle() != Some(Lifecycle::Started) || state.idle() {
            return Err(Refusal::AlreadyThere);
        }
        if state.running() {
            let _ = self.enter_change();
            let _ = self.finish_third();
            self.leave_change();
        }
        Ok(())
    }

    /// 0xedb25c, which the pipeline enters when the channel has read a frame.
    pub fn complete_third_frame(&mut self) {
        if self.operation(Operation::Third) == LAST_FRAME {
            let _ = self.enter_change();
            let critical = self.ports.enter_critical();
            self.set_operation(Operation::Third, OperationState::IDLE);
            let _ = self.finish_channel();
            self.ports.leave_critical(critical);
            if self.deliver_third_frame() {
                self.memory.write_u32(third::COMPLETION, 0);
            }
            let target = self.memory.read_u32(third::TARGET);
            self.memory.write_u32(third::DELIVERED, target);
            self.leave_change();
        }
        if self.operation(Operation::Third).running() {
            self.deliver_third_frame();
            self.settle_channel();
            let target = self.memory.read_u32(third::TARGET);
            self.memory.write_u32(third::DELIVERED, target);
            let next = if target == STATISTICS_BANKS[0] { Bank::Second } else { Bank::First };
            self.memory.write_u32(third::TARGET, STATISTICS_BANKS[next.word() as usize - 1]);
            self.memory.write_u32(third::TARGET_BANK, next.word());
        }
    }

    fn deliver_third_frame(&mut self) -> bool {
        let callback = StockCode(self.memory.read_u32(third::COMPLETION));
        if !callback.is_set() {
            return false;
        }
        let bank = self.memory.read_u32(third::TARGET_BANK);
        let results = bank.checked_sub(1).map(|index| field::CHANNEL_RESULTS.plus(field::CHANNEL_RESULTS_STRIDE.wrapping_mul(index as u16)));
        let (at, bit) = changes::QUAD_SELECTION_CLEARED;
        let quad_companion = self.memory.read_u8(at) & bit != 0;
        let frame = ThirdFrame { buffer: StockData(self.memory.read_u32(third::TARGET)), results, quad_companion };
        self.ports.deliver_third_frame(callback, &frame);
        true
    }

    /// 0xee0440, 0xee04d0.
    fn settle_channel(&mut self) {
        if self.memory.read_u32(field::CHANNEL_TOGGLE) != Settling::Counting.word() {
            return;
        }
        match self.memory.read_u8(third::SETTLING_FRAMES) {
            0 => {
                self.memory.write_u32(field::CHANNEL_TOGGLE, Settling::Settled.word());
                self.request(Work::QuadSelection);
            }
            left => self.memory.write_u8(third::SETTLING_FRAMES, left - 1),
        }
    }

    /// 0xee740c.
    pub(crate) fn prepare_profile_limits(&mut self) {
        let (at, bit) = third::changes::PROFILE_LIMITS;
        if self.memory.read_u8(at) & bit == 0 {
            return;
        }
        let profile = self.current_profile();
        let rectangle = self.ports.configured_rectangle(profile);
        let shift = self.profiles.first_shift(profile);
        let width = (rectangle.width as u16).wrapping_add(self.profiles.class_limit(profile) as u16);
        let limits = [
            rectangle.top as u16 >> shift,
            rectangle.height as u16 >> shift,
            rectangle.left as u16,
            width,
        ];
        for (at, value) in third::PROFILE_LIMITS.into_iter().zip(limits) {
            self.memory.write_u16(at, value);
        }
        self.add_to_mask(Mask::Geometry, 0x8);
        self.memory.clear_bits_u8(at, bit);
    }

    /// 0xee778c.
    fn prepare_fixed_windows(&mut self) {
        let (at, bit) = third::changes::FIXED_WINDOWS;
        if self.memory.read_u8(at) & bit == 0 {
            return;
        }
        let request = self.subscribed(Subscription::Grouped(12)).then(|| self.fixed_request());
        let framing = self.current_framing();
        self.fixed_windows(&framing, request.as_ref());
        self.add_to_mask(Mask::Geometry, 0x20);
        self.memory.clear_bits_u8(at, bit);
    }

    fn fixed_request(&self) -> FixedWindows {
        let mut request = FixedWindows { count: self.memory.read_u8(third::FIXED), ..FixedWindows::default() };
        for (index, window) in request.windows.iter_mut().enumerate() {
            let word = |offset| self.memory.read_u32(third::FIXED.plus(4 + 16 * index as u16 + offset));
            *window = FixedWindow { top: word(0), left: word(4), width: word(8), height: word(12) };
        }
        request
    }

    /// 0xee7894.
    fn prepare_tracked_windows(&mut self) {
        let (at, bit) = third::changes::TRACKED_WINDOWS;
        if self.memory.read_u8(at) & bit == 0 {
            return;
        }
        let request = self.subscribed(Subscription::Grouped(13)).then(|| ExtendedRequest {
            grid: self.grid_request(super::windows::GridKind::Extended),
            tracking: self.tracking_request(),
        });
        let framing = self.current_framing();
        self.tracked_windows(&framing, request.as_ref());
        self.add_to_mask(Mask::Geometry, 0x80);
        self.memory.clear_bits_u8(at, bit);
    }

    fn extended_word(&self, offset: u16) -> u32 { self.memory.read_u32(field::grids::EXTENDED.plus(offset)) }

    fn tracking_request(&self) -> Option<Tracking> {
        let word = |offset| self.extended_word(offset);
        (word(0x2c) != 0).then(|| Tracking {
            centre: [word(0x10), word(0x14)],
            top: word(0x18),
            left: word(0x1c),
            width: word(0x20),
            height: word(0x24),
            direction: match word(0x28) {
                0 => TrackDirection::Left,
                2 => TrackDirection::Up,
                3 => TrackDirection::Down,
                _ => TrackDirection::Right,
            },
        })
    }

    /// 0xee39c4. False leaves the channel marked as running for `finish_channel` to end.
    fn start_channel(&mut self, payloads: bool, formatted: bool, mut accepted: bool) -> bool {
        if !self.operation(Operation::Channel).idle() {
            return true;
        }
        self.request(Work::Output);
        self.request(Work::FourthCompanion);
        self.set_changes(2, if payloads { 0xfe } else { 0xf8 });
        self.set_changes(3, 0x3);
        if !formatted {
            self.clear_request(Work::Tertiary);
            self.clear_changes(2, 0xf6);
        }
        self.clear_request(Work::Output);
        if formatted {
            accepted &= self.send_format().is_ok();
        }
        accepted &= self.send_alignment();
        accepted &= self.update_filter();
        accepted &= self.update_filter_count();
        self.claim(Stage::Format);
        self.claim(Stage::Base);
        self.finish(Stage::Base);
        if formatted {
            self.finish(Stage::Format);
        }
        accepted &= self.send_geometry().is_ok();
        if !self.scan_claimed() {
            let (at, bit) = changes::SCAN_CLAIM;
            self.memory.set_bits_u8(at, bit);
            self.subscribe(Subscription::ScanConfiguration, true);
            self.submit_policy_scan();
        }
        if formatted {
            if payloads {
                self.claim(Stage::PrimaryPayload);
                self.claim(Stage::SecondaryPayload);
                self.update_payloads();
            }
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
        accepted &= self.send_apply().is_ok();
        accepted &= self.send_enable().is_ok();
        accepted &= self.send_disable().is_ok();
        self.set_operation(Operation::Channel, OperationState::RUNNING);
        if !accepted {
            return false;
        }
        self.write_start_record();
        if !self.ports.start_stages(self.pipeline_channel(), CHANNEL_STAGES, third::START_RECORD) {
            return false;
        }
        for at in [third::TARGET_BANK, field::CHANNEL_KEPT, field::CHANNEL_TARGET] {
            self.memory.write_u32(at, Bank::First.word());
        }
        self.memory.write_u32(third::TARGET, STATISTICS_BANKS[0]);
        self.memory.write_u32(field::CHANNEL_TOGGLE, Settling::Counting.word());
        self.memory.write_u8(third::SETTLING_FRAMES, SETTLING_FRAMES);
        self.memory.write_u32(third::DELIVERED, 0);
        self.keep_channel_results(Some(Bank::First));
        self.keep_channel_results(Some(Bank::Second));
        true
    }

    /// 0xee0804, 0xee074c.
    fn write_start_record(&mut self) {
        let record = third::START_RECORD;
        self.memory.fill(record, third::START_RECORD_BYTES, 0);
        self.memory.write_u32(record.plus(8), 1);
        self.memory.write_u32(record.plus(0x24), self.ports.frame_completion(Operation::Third).0);
        self.memory.write_u32(record.plus(0x64), 1);
        let mut destinations = StatisticsDestinations::default();
        for (stage, regions) in destinations.0.iter_mut().zip(STAGE_REGIONS) {
            for (slot, &region) in stage.iter_mut().zip(regions) {
                *slot = StockData(STATISTICS_BANKS[0].wrapping_add(self.ports.statistics_offset(region)));
            }
        }
        for (index, word) in crate::stock::statistics::destination_record(&destinations)[2..11].iter().enumerate() {
            self.memory.write_u32(record.plus(0x38 + 4 * index as u16), *word);
        }
    }

    /// The colour pattern's phase and the scales the channel reads the sensor with (0xee2f1c).
    /// False also when no scale gives the phase, because the pattern's pair has no columns.
    fn send_alignment(&mut self) -> bool {
        if !self.requested(Work::FourthCompanion) {
            return true;
        }
        let mut accepted = true;
        if self.subscribed(Subscription::Fourth) {
            let profile = self.current_profile();
            let phase = self.advanced_alignment(profile);
            let rows = match self.profiles.first_pair_scale(profile) >> self.profiles.selection_shift(profile) {
                1 => PairRatio::One,
                2 => PairRatio::Two,
                4 => PairRatio::Four,
                _ => PairRatio::Eight,
            };
            let columns = match self.profiles.second_pair_scale(profile) {
                1 => PairRatio::One,
                2 => PairRatio::Two,
                4 => PairRatio::Four,
                8 => PairRatio::Eight,
                _ => match self.matching_ratio(profile, phase[1]) {
                    Some(ratio) => ratio,
                    None => return false,
                },
            };
            self.memory.write_u32(third::ALIGNMENT_LEVEL, 0x80);
            accepted = self.ports.set_alignment(&SensorAlignment { phase, rows, columns });
        }
        self.clear_request(Work::FourthCompanion);
        accepted
    }

    /// The largest ratio that reads the columns in the phase `wanted`.
    fn matching_ratio(&mut self, profile: ProfileHandle, wanted: u8) -> Option<PairRatio> {
        let columns = NonZeroU32::new(self.profiles.tables().default_pair().first)?;
        let candidates = [(PairRatio::Eight, 8), (PairRatio::Four, 4), (PairRatio::Two, 2)];
        let found = candidates.into_iter().find(|&(_, scale)| self.advanced_column_phase(profile, columns, scale) == wanted);
        Some(found.map_or(PairRatio::Eight, |(ratio, _)| ratio))
    }

    /// 0xef5c00 mode 2.
    fn advanced_column_phase(&mut self, profile: ProfileHandle, columns: NonZeroU32, scale: u32) -> u8 {
        let class = self.profiles.class_of(profile);
        let left = self.ports.configured_rectangle(profile).left;
        let shifted = left.wrapping_mul(scale).wrapping_add(class.attributes[1] as u32).wrapping_add((class.second_flag == 2) as u32);
        let whole = (scale / columns).wrapping_mul(columns.get()).wrapping_add(columns.get());
        ((shifted % columns).wrapping_add(whole).wrapping_sub(scale) % columns) as u8
    }

    /// 0xee3258.
    fn update_filter(&mut self) -> bool {
        let (at, bit) = third::changes::FILTER;
        if self.memory.read_u8(at) & bit == 0 {
            return true;
        }
        let accepted = !self.subscribed(Subscription::Fourth) || self.send_filter();
        self.memory.clear_bits_u8(at, bit);
        accepted
    }

    /// 0xedf658. An unknown filter leaves the pipeline's as it is.
    fn send_filter(&mut self) -> bool {
        let channel = self.pipeline_channel();
        let filter = third::FILTER;
        self.ports.read_filter(channel, filter);
        let first_byte = self.memory.read_u8(field::grids::EXTENDED.plus(0x40));
        self.memory.write_u8(filter, first_byte);
        self.memory.write_u8(filter.plus(0xc), 0);
        for (index, selector) in filter_selectors(self.extended_word(0x3c)).into_iter().enumerate() {
            self.memory.write_u32(filter.plus(4 + 4 * index as u16), selector);
        }
        let second = if self.extended_word(0x2c) != 0 { self.extended_word(0x30) } else { 0 };
        let (first_byte, set, tail) = match self.extended_word(0) {
            0 => {
                let limit = self.memory.read_i16(field::grids::EXTENDED.plus(0xa));
                let set = if limit as i32 <= self.ports.byte(ConfigOffset(37644)) as i32 {
                    3
                } else {
                    match self.ports.byte(ConfigOffset(37633)) {
                        set @ 0..=3 => set,
                        _ => 0,
                    }
                };
                (None, set, 34718)
            }
            2 => (Some(34717), self.filter_set(37634), 34718),
            3 => (Some(34716), self.filter_set(37635), 34721),
            4 => (None, self.filter_set(37634), 35718),
            5 => (None, self.filter_set(37634), 34943),
            _ => return true,
        };
        if let Some(offset) = first_byte {
            let value = self.ports.byte(ConfigOffset(offset));
            self.memory.write_u8(filter, value);
        }
        self.load_filter_set(set, second != 0);
        for index in 0..3 {
            let value = self.ports.byte(ConfigOffset(tail + index));
            self.memory.write_u8(filter.plus(0x44 + index as u16), value);
        }
        self.ports.write_filter(channel, filter)
    }

    fn filter_set(&mut self, offset: u32) -> u8 { self.ports.byte(ConfigOffset(offset)) & 0xf }

    /// 0xedeec0.
    fn load_filter_set(&mut self, set: u8, second: bool) {
        let block = filter_block(set);
        let filter = third::FILTER;
        for (at, from) in [(0x10, 0), (0x28, 0x18), (0x36, if second { 0x32 } else { 0x25 })] {
            let value = self.ports.byte(ConfigOffset(block + from));
            self.memory.write_u8(filter.plus(at), value);
            let value = self.ports.byte(ConfigOffset(block + from + 1));
            self.memory.write_u16(filter.plus(at + 2), value as u16);
            for index in 0..5 {
                let value = self.ports.halfword(ConfigOffset(block + from + 2 + 2 * index));
                self.memory.write_u16(filter.plus(at + 4 + 2 * index as u16), value);
            }
        }
        for index in 0..5 {
            let value = self.ports.halfword(ConfigOffset(block + 0xd + 2 * index));
            self.memory.write_u16(filter.plus(0x1e + 2 * index as u16), value);
        }
    }

    /// 0xee32d0, 0xedf984.
    fn update_filter_count(&mut self) -> bool {
        let (at, bit) = third::changes::FILTER_COUNT;
        if self.memory.read_u8(at) & bit == 0 {
            return true;
        }
        let mut accepted = true;
        if self.subscribed(Subscription::Fourth) {
            let kind = self.memory.read_u32(field::grids::RECORD).min(5);
            let limit = self.ports.halfword(FILTER_COUNT_LIMIT);
            accepted = self.ports.set_filter_count(self.pipeline_channel(), kind, limit);
        }
        self.memory.clear_bits_u8(at, bit);
        accepted
    }

    /// 0xee561c.
    fn submit_policy_scan(&mut self) {
        if !self.requested(Work::ScanConfiguration) {
            return;
        }
        if self.scan_claimed() {
            self.build_policy_scan();
        }
        self.clear_request(Work::ScanConfiguration);
    }

    /// The scan that runs while no scan operation does (0xedc560, 0xeef4b0).
    fn build_policy_scan(&mut self) {
        let profile = self.current_profile();
        let limit = self.memory.read_i16(parameters::SECONDARY_LIMIT);
        let tenths = self.ports.limit_tenths(limit);
        let output = self.ports.output_level();
        let selector = match self.ports.byte(WEIGHT_SELECTOR) {
            selector @ 5..=10 => selector,
            _ => 0,
        };
        let [first, second, third] = self.ports.light_source_gains(selector, limit);
        let mut scan = ScanObject::ZERO;
        self.ports.default_scan_object(&mut scan);
        let settings = [
            PolicySetting::Shared(ScanSetting::RecordProcessing(self.record_processing(profile, 1).kind)),
            PolicySetting::Shared(ScanSetting::Format(0)),
            PolicySetting::Shared(ScanSetting::OffsetSum(limit as i32 as u32)),
            PolicySetting::Shared(ScanSetting::OffsetSumLow(limit as u16)),
            PolicySetting::Shared(ScanSetting::Limit(limit as u16)),
            PolicySetting::Tenths(tenths),
            PolicySetting::TenthsFraction(0),
            PolicySetting::Shared(ScanSetting::LimitTenths(tenths)),
            PolicySetting::Shared(ScanSetting::WhiteBalance([second, first, third])),
            PolicySetting::Shared(ScanSetting::OutputLevel(output)),
            PolicySetting::Defaults,
            PolicySetting::Shared(ScanSetting::Rate(self.memory.read_u16(status::RATE))),
            PolicySetting::Stages,
        ];
        for setting in settings {
            self.ports.set_on(&mut scan, setting);
        }
        let kind = self.profiles.class_kind(profile);
        self.ports.submit_scan_object(&mut scan, kind);
    }
}
