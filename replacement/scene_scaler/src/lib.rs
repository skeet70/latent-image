#![no_std]
#![forbid(unsafe_code)]

//! The scaler that makes the smaller pictures the scene recognition reads: its preparation for
//! one live picture (0xeef8e8).

pub mod layout;

use layout::{Filter, Level, Levels, Limit, ScalerState, Slot, Transform, Windows, PICTURES};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(transparent)]
pub struct BusAddress(pub u32);

impl BusAddress {
    const UNCACHED: u32 = 0x4000_0000;

    /// 0x740e24, cut to the converter's sixteen bytes.
    const fn for_converter(self) -> Self { Self((self.0 | Self::UNCACHED) & !15) }

    const fn after(self, bytes: u32) -> Self { Self(self.0.wrapping_add(bytes).wrapping_add(15) & !15) }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(C)]
pub struct SceneRequest {
    pub pictures: [BusAddress; PICTURES],
    /// Memory for the smaller pictures.
    pub work: BusAddress,
    pub line_bytes: u32,
    pub lines: u32,
    pub samples: u32,
    /// 0 in live view.
    pub unread: [u32; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SettingOffset(pub u16);

pub trait Settings {
    fn byte(&self, offset: SettingOffset) -> u8;

    fn halfword(&self, offset: SettingOffset) -> u16 { u16::from_le_bytes([self.byte(offset), self.byte(SettingOffset(offset.0 + 1))]) }

    fn limited(&self, offset: SettingOffset, most: u8) -> u32 { self.byte(offset).min(most) as u32 }

    fn limited_halfword(&self, offset: SettingOffset, most: u16) -> u32 { self.halfword(offset).min(most) as u32 }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Block {
    Wide,
    Middle,
    Narrow,
}

impl Block {
    const MOST: u16 = 128;

    const fn samples(self) -> u16 {
        match self {
            Self::Wide => 128,
            Self::Middle => 64,
            Self::Narrow => 32,
        }
    }

    const fn whole(self, samples: u16) -> u16 {
        let mask = self.samples() as u32 - 1;
        ((samples as u32 + mask) & !mask) as u16
    }

    /// The widest block whose whole number fits the line, with the samples it covers.
    const fn fitting(samples: u16, line_bytes: u16) -> (Self, u16) {
        if samples < Self::Narrow.samples() {
            return (Self::Narrow, Self::Narrow.whole(samples));
        }
        let wide = Self::Wide.whole(samples);
        if samples >= Self::Middle.samples() && wide <= line_bytes {
            return (Self::Wide, wide);
        }
        let middle = Self::Middle.whole(samples);
        if middle <= line_bytes {
            return (Self::Middle, middle);
        }
        (Self::Narrow, Self::Narrow.whole(middle))
    }

    const fn transfer(self, covered: u16) -> u16 {
        if covered <= Self::MOST {
            return covered;
        }
        let mut width = self.samples();
        while width < Self::MOST && covered % (2 * width) == 0 {
            width *= 2;
        }
        width
    }
}

impl Level {
    /// Leaves the two buffer addresses, which each conversion sets.
    fn prepare(&mut self, first: bool, line_bytes: u32, samples: u32, lines: u16, transform: &Transform) {
        self.source_line_bytes = (if first { line_bytes >> 1 } else { line_bytes }) as u16;
        self.source_samples = (if first { samples >> 1 } else { samples }) as u16;
        self.source_lines = lines;
        self.follows = !first as u32;
        self.enabled = 1;
        self.line_bytes = line_bytes as u16;
        self.samples = self.source_samples >> 1;
        self.lines = lines >> 1;
        self.limit = if first { transform.first_limit } else { transform.following_limit };
        self.filter = transform.filter;
        let (block, covered) = Block::fitting(self.samples, self.line_bytes);
        self.transfer = block.transfer(covered);
        self.half_block = (block.samples() >> 1) as u8;
        self.source_half_block = self.half_block;
        self.source_transfer = self.transfer << 1;
    }
}

impl Levels {
    const USED: u8 = 5;

    fn prepare(&mut self, line_bytes: u32, samples: u32, lines: u32, transform: &Transform) {
        self.used = Self::USED;
        self.next = [1; PICTURES];
        let (mut samples, mut lines) = (samples, lines as u16);
        for (index, level) in self.levels.iter_mut().enumerate() {
            if index >= Self::USED as usize {
                *level = Level::default();
                continue;
            }
            level.prepare(index == 0, line_bytes, samples, lines, transform);
            (samples, lines) = (level.samples as u32, level.lines);
        }
    }
}

impl Transform {
    fn from_settings(settings: &impl Settings) -> Self {
        let flags = settings.byte(SettingOffset(20993));
        let flag = |bit: u8| flags >> bit & 1;
        let limits = [20994, 20996].map(|offset| settings.limited_halfword(SettingOffset(offset), 2047));
        let shifts = [(21001, 7), (21000, 15), (20999, 31)].map(|(offset, most)| settings.limited(SettingOffset(offset), most));
        let limit = |most: u32| Limit { enabled: flag(3) as u32, most: most as u16, unused: 0 };
        Self {
            mask: u32::MAX,
            flags: [flag(0), flag(1), flag(2), flag(3)],
            limits,
            // Stock takes 20998 only when it is 0.
            offset: 0,
            shifts,
            filter: Filter {
                second_flag: flag(1) as u32,
                scaled_shifts: [shifts[2], shifts[1], shifts[0]].map(|shift| (shift << 2) as u8),
                values: [21002, 21003, 21004, 21005].map(|offset| settings.byte(SettingOffset(offset))),
                unused: 0,
            },
            first_limit: limit(limits[1]),
            following_limit: limit(limits[0]),
        }
    }
}

impl Windows {
    const SINGLE: Self = Self { columns: 1, rows: 1, origin: [0, 0], width: 23, height: 23, steps: [4, 4], count: 1 };
    const MOST_ACROSS: u8 = 16;
    const LONGEST_STEP: u16 = 2048;

    /// `None` when the configured windows do not fit the picture.
    fn from_settings(settings: &impl Settings, samples: u32, lines: u32) -> Option<Self> {
        let [columns, rows] = [21006, 21007].map(|offset| settings.byte(SettingOffset(offset)).clamp(1, Self::MOST_ACROSS) as u32);
        let [width, height] = [21012, 21013].map(|offset| settings.byte(SettingOffset(offset)) as u32);
        let steps = [21014, 21016].map(|offset| settings.halfword(SettingOffset(offset)));
        if !(1..=254).contains(&width) || height == 0 || steps.iter().any(|&step| step > Self::LONGEST_STEP) {
            return None;
        }
        let steps = steps.map(u32::from);
        if (columns - 1) * steps[0] + width > samples >> 1 || (rows - 1) * steps[1] + height > lines {
            return None;
        }
        let [column, row] = [21008, 21010].map(|offset| settings.halfword(SettingOffset(offset)) as u32);
        Some(Self { columns, rows, origin: [column & !3, row], width, height, steps, count: columns * rows })
    }
}

impl layout::Statistics {
    fn from_settings(settings: &impl Settings) -> Self {
        let byte = |offset, most| settings.limited(SettingOffset(offset), most);
        Self {
            level: settings.halfword(SettingOffset(21018)) as u32,
            shift: byte(21020, 63),
            kind: byte(21021, 6),
            unused: [0, 0],
            gains: [byte(21022, 15), byte(21023, 15), byte(21024, 15), byte(21025, 15)],
            divisor: byte(21026, 15).max(1),
            threshold: byte(21027, 63),
            floor: byte(21028, 255),
            ceiling: settings.limited_halfword(SettingOffset(21029), 511),
            weights: [byte(21031, 255), byte(21032, 255), byte(21033, 15)],
            limits: [settings.limited_halfword(SettingOffset(21034), 511), settings.limited_halfword(SettingOffset(21036), 16383)],
        }
    }
}

impl ScalerState {
    const HALVES: u32 = 2;

    /// The converter has to be started anew before the first conversion (0xda5f34).
    pub fn prepare(&mut self, request: &SceneRequest, settings: &impl Settings) {
        self.request = *request;
        self.pictures = request.pictures.map(BusAddress::for_converter);
        (self.lines, self.samples, self.line_bytes, self.halves) = (request.lines, request.samples, request.line_bytes, Self::HALVES);
        self.transform = Transform::from_settings(settings);
        self.levels.prepare(request.line_bytes, request.samples, request.lines, &self.transform);
        self.windows = Windows::from_settings(settings, request.samples, request.lines).unwrap_or(Windows::SINGLE);
        self.results = layout::RESULTS;
        self.place_smaller_pictures(request.work);
        self.statistics = layout::Statistics::from_settings(settings);
    }

    /// Two sets of smaller pictures, side by side in the same lines; every picture after the
    /// first writes the second set.
    fn place_smaller_pictures(&mut self, work: BusAddress) {
        let line_bytes = self.line_bytes;
        let [_, second, third, _, fifth, ..] = &self.levels.levels;
        let below = |level: &Level| line_bytes.wrapping_mul(level.source_lines as u32);
        let places = |first: BusAddress| {
            let beside_first = first.after(second.source_samples as u32);
            let beside_second = beside_first.after(third.source_samples as u32);
            [
                first,
                beside_first,
                beside_first.after(below(third)),
                beside_second,
                beside_second.after(below(fifth)),
                beside_second.after(fifth.source_samples as u32),
            ]
        };
        let first = places(work);
        let second = places(work.after(line_bytes >> 1));
        for (index, (slot, &picture)) in self.slots.iter_mut().zip(&self.pictures).enumerate() {
            *slot = Slot { picture, smaller: if index == 0 { first } else { second } };
        }
    }
}
