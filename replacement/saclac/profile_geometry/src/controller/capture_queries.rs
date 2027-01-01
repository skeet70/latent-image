#![forbid(unsafe_code)]

//! What the capture asks of the controller besides its outputs: a hold on the output stage, and
//! numbers that follow from the sensor mode and the configuration.

use core::num::NonZeroU32;

use super::changes::Subscription;
use super::{ProfileGeometry, Refusal, Status, Tables};
use crate::memory::Memory;
use crate::ports::{CaptureControls, ChannelPorts, ConfigOffset, LineRequest, Ports, Stages};
use crate::profile::ProfileHandle;
use crate::stock::layout::{controller as field, parameters, AUXILIARY_SETTING};

const REACHED_LEVEL: ConfigOffset = ConfigOffset(0x1df0);
const CLASS_SWITCHES: ConfigOffset = ConfigOffset(0xb2);
const UPPER_CLASS_OFF: u8 = 0x10;
const FLASH_PIN: u32 = 19;
/// The configured upper limits (0xee6f7c), one row per zone from zone 2 on, by the caller's kind.
const UPPER_LIMITS: [[u32; 2]; 9] = [
    [0x1df1, 0x1e04],
    [0x1df3, 0x1e06],
    [0x1df5, 0x1e08],
    [0x1df7, 0x1e0a],
    [0x1df9, 0x1e0c],
    [0x1dfb, 0x1e0e],
    [0x1dfd, 0x1e10],
    [0x1dff, 0x1e12],
    [0x1e01, 0x1e14],
];
const FIRST_ZONE: u32 = 2;
const LINE_PROFILE: ProfileHandle = ProfileHandle(29);
const MOST_LINE_STEPS: u32 = 6;
const LINE_LENGTHS: [ConfigOffset; 2] = [ConfigOffset(0x228c), ConfigOffset(0x228e)];
const AREA_SHARE: ConfigOffset = ConfigOffset(0x254);

const fn whole_sixes(value: u32) -> u32 { value / 6 * 6 }

impl<M: Memory, P: Ports, T: Tables> ProfileGeometry<M, P, T> {
    /// 0xedb140.
    pub fn aspect_sum(&self, profile: ProfileHandle, first: i16, second: i16) -> i16 {
        self.profiles.aspect_value(profile).wrapping_add(first).wrapping_add(second)
    }

    /// The reading of converter channel 5, and whether it has reached the configured level; a
    /// failed reading has not (0xedb19c).
    pub fn level_reached(&mut self) -> (u8, bool) {
        let reading = self.read_adc_channel5();
        let reached = reading.status == 0 && reading.value >= self.ports.byte(REACHED_LEVEL);
        (reading.value, reached)
    }

    /// 0xedb208: 2 for a limit up to the configured one of `level`'s zone, 1 for the lowest limit,
    /// else 0. `kind` is 0 or 1.
    pub fn limit_class(&mut self, kind: u32, level: i16, limit: i16) -> u32 {
        let hundreds = (level as i32 + 50) / 100 * 100;
        let zone = self.ports.rate_code(hundreds as i16 as i32 as u32).max(FIRST_ZONE);
        let row = UPPER_LIMITS.get((zone - FIRST_ZONE) as usize).or(UPPER_LIMITS.last());
        let upper = row.and_then(|row| row.get(kind as usize)).map_or(i16::MIN, |&offset| self.ports.signed_halfword(ConfigOffset(offset)));
        if self.ports.byte(CLASS_SWITCHES) & UPPER_CLASS_OFF == 0 && upper >= limit {
            2
        } else {
            (limit == i16::MIN) as u32
        }
    }

    /// 0xef68bc with 0xee8240; 0 for more than six steps, `None` when the sensor mode has no
    /// scale.
    pub fn line_length(&mut self, steps: u32) -> Option<u32> {
        let [length, width] = LINE_LENGTHS.map(|offset| self.ports.halfword(offset) as u32);
        if steps > MOST_LINE_STEPS {
            return Some(0);
        }
        let first = NonZeroU32::new(self.profiles.scaled_first(LINE_PROFILE, false) as u32)?;
        let second = NonZeroU32::new(self.profiles.scaled_second(LINE_PROFILE, false) as u32)?;
        let share = self.memory.read_u32(parameters::AREA).wrapping_mul(self.ports.byte(AREA_SHARE) as u32);
        let shortened = length.wrapping_sub(share / first).wrapping_mul(2) / 3;
        let part = whole_sixes((shortened / second) >> 2);
        let rest = width.wrapping_sub(part.wrapping_mul(4)) >> 1;
        let middle = whole_sixes((steps.wrapping_mul(part).wrapping_add(part) >> 1).wrapping_add(rest));
        let whole = whole_sixes(MOST_LINE_STEPS.wrapping_sub(210).wrapping_add(middle));
        Some(whole_sixes(whole.wrapping_add(3)).wrapping_add(24))
    }
}

impl<M: Memory, P, T> ProfileGeometry<M, P, T> {
    /// 0xee8bc0.
    pub fn set_auxiliary_setting(&mut self, setting: u32) { self.memory.write_u32(AUXILIARY_SETTING, setting) }

    /// 0xee8be4.
    pub fn auxiliary_setting(&self) -> u32 { self.memory.read_u32(AUXILIARY_SETTING) }
}

impl<M, P: CaptureControls, T> ProfileGeometry<M, P, T> {
    /// 0xee8c18.
    pub fn hold_flash_line(&mut self, held: bool) { self.ports.set_pin_mode(FLASH_PIN, !held as u32) }

    /// Requests the display's `line`, or changes no field (0xed8048).
    pub fn request_display_line(&mut self, line: Option<u16>) {
        self.ports.set_line_request(match line {
            Some(line) => LineRequest { line, enabled: 1, fields: 0b101 },
            None => LineRequest { line: 1, enabled: 1, fields: 0 },
        });
    }
}

impl<M: Memory, P: ChannelPorts, T: Tables> ProfileGeometry<M, P, T> {
    /// 0xee40e8.
    pub fn hold_output_stage(&mut self) -> Status {
        if self.memory.read_u32(field::PRIMARY_HOLD) != 0 {
            return Ok(());
        }
        if !self.subscribe_output() {
            return Err(Refusal::PipelineRefused);
        }
        self.memory.write_u32(field::PRIMARY_HOLD, 1);
        Ok(())
    }

    /// 0xee4128.
    pub fn release_output_stage(&mut self) {
        if self.memory.read_u32(field::PRIMARY_HOLD) != 1 {
            return;
        }
        self.memory.write_u32(field::PRIMARY_HOLD, 0);
        if self.primary_quiet() {
            self.unsubscribe(Subscription::Output);
            self.ports.release(super::lifecycle::SHARED_CHANNEL, Stages(0x1));
        }
    }
}
