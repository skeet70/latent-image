use crate::shadow::{Field, FieldBits, RuntimeIndex, SavedOffset, Storage, RUNTIME_WORDS};
use crate::{Bank, Engine, Hardware, Register};

macro_rules! word_type {
    ($($name:ident),+ $(,)?) => { $(
        #[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
        pub struct $name(pub u32);
    )+ };
}
word_type!(RegisterWord, CallbackId, ConfigurationSelector, CaptureMode, ConfigurationAuxiliary,
    CommitPending, RegistrationId, FloatBits, ColorWord, CoordinateOffset);
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Opacity(pub u8);

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RuntimeState {
    pub selector: ConfigurationSelector,
    pub mode: CaptureMode,
    pub auxiliary: ConfigurationAuxiliary,
    pub pending: CommitPending,
    pub registration: RegistrationId,
    pub completion_callbacks: [Option<CallbackId>; 6],
    pub secondary_callbacks: [Option<CallbackId>; 6],
    pub capture_count: u8,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PlaneRegisters {
    pub origin: RegisterWord,
    pub layout: RegisterWord,
    pub stride: RegisterWord,
    pub address: RegisterWord,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RectangleRegisters {
    pub horizontal: RegisterWord,
    pub vertical: RegisterWord,
}
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SavedRegisters {
    pub control: RegisterWord,
    pub geometry_control: RegisterWord,
    pub format: RegisterWord,
    pub timing: RegisterWord,
    pub extent: RegisterWord,
    pub sync: RegisterWord,
    pub engine_one_control: RegisterWord,
    pub window_start: RegisterWord,
    pub window_end: RegisterWord,
    pub output_start: RegisterWord,
    pub output_end: RegisterWord,
    pub horizontal_scale: RegisterWord,
    pub vertical_scale: RegisterWord,
    pub origin: RegisterWord,
    pub crop_start: RegisterWord,
    pub crop_end: RegisterWord,
    pub crop_step: RegisterWord,
    pub auxiliary_start: RegisterWord,
    pub auxiliary_end: RegisterWord,
    pub auxiliary_step: RegisterWord,
    pub output_control: RegisterWord,
    pub plane_control: RegisterWord,
    pub auxiliary_control: RegisterWord,
    pub primary_planes: [PlaneRegisters; 4],
    pub primary_control: RegisterWord,
    pub secondary_control: RegisterWord,
    pub overlay_control: RegisterWord,
    pub secondary_planes: [PlaneRegisters; 4],
    pub rectangle_mask: RegisterWord,
    pub two_rectangles: [RectangleRegisters; 2],
    pub ten_rectangles: [RectangleRegisters; 10],
    pub default_levels: [RegisterWord; 2],
    pub level_selectors: RegisterWord,
    pub default_colors: [RegisterWord; 4],
    pub color_selectors: RegisterWord,
    pub default_opacities: RegisterWord,
    pub opacity_selectors: RegisterWord,
    pub two_extents: [RegisterWord; 2],
    pub overlay_start: RegisterWord,
    pub overlay_end: RegisterWord,
    pub overlay_step: RegisterWord,
    pub overlay_format: RegisterWord,
    pub overlay_address: RegisterWord,
    pub overlay_stride: RegisterWord,
    pub overlay_enable: RegisterWord,
    pub interrupt_control: RegisterWord,
    pub interrupt_start: RegisterWord,
    pub interrupt_end: RegisterWord,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RectangleExtent { pub width: i16, pub height: i16 }
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RectangleInput {
    pub coordinates: [FloatBits; 4],
    pub extent: RectangleExtent,
    pub level: FloatBits,
    pub color: ColorWord,
    pub opacity: Opacity,
    pub reverse: u8,
}
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PreparationInput {
    pub origin: RegisterWord,
    pub primary_origins: [RegisterWord; 4],
    pub secondary_origins: [RegisterWord; 4],
    pub vertical_offset: CoordinateOffset,
    pub horizontal_offset: CoordinateOffset,
    pub geometry_control: RegisterWord,
    pub rectangle_mask: RegisterWord,
    pub two_rectangles: [RectangleRegisters; 2],
    pub two_reverse: [u8; 2],
    pub ten_rectangles: [RectangleRegisters; 10],
    pub ten_reverse: [u8; 10],
    pub two_records: [RectangleInput; 2],
    pub ten_records: [RectangleInput; 10],
}
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct EngineState {
    pub runtime: RuntimeState,
    pub saved: SavedRegisters,
    pub input: PreparationInput,
}
impl EngineState { pub fn zero() -> Self { Self::default() } }
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CommitOptions { pub alternate_masks: bool, pub reverse_vertical: bool }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompletionList { First, Second }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CompletionSlot { pub list: CompletionList, index: usize }
impl CompletionSlot {
    pub fn new(list: CompletionList, index: usize) -> Option<Self> {
        if index < 6 { Some(Self { list, index }) } else { None }
    }
    pub const fn index(self) -> usize { self.index }
}
pub trait CompletionCallbacks {
    fn prepared(&mut self, _engine: Engine, _state: &EngineState) {}
    fn call(&mut self, callback: CallbackId, slot: CompletionSlot, engine: Engine, runtime: &mut RuntimeState);
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CaptureConfiguration {
    pub mode: CaptureMode,
    pub selector: ConfigurationSelector,
    pub auxiliary: ConfigurationAuxiliary,
}
impl RuntimeState { pub fn zero() -> Self { Self::default() } }
impl SavedRegisters { pub fn zero() -> Self { Self::default() } }
impl PreparationInput { pub fn zero() -> Self { Self::default() } }
pub trait Registration {
    /// Engine zero uses persistent scheduler order 1, phase 0; engine one registers a direct callback address on IRQ 14.
    fn register_commit(&mut self, engine: Engine) -> i32;
}
/// Each scanout register the first capture reads, in stock order, and the saved-image byte offset it is stored at.
/// Register 0x18 exists on engine one only; the rectangle mask (register 0x108, saved 0xe8) is not read.
pub const CAPTURE_WORDS: [(u16, u16); 104] = [
    (0x0,0x0), (0x4,0x4), (0x8,0x8), (0xc,0xc), (0x10,0x10), (0x14,0x14), (0x18,0x18), (0x1c,0x1c),
    (0x20,0x20), (0x38,0x24), (0x3c,0x28), (0x88,0x2c), (0x8c,0x30), (0x24,0x34), (0x28,0x38), (0x2c,0x3c),
    (0x30,0x40), (0xd4,0x44), (0xd8,0x48), (0xdc,0x4c), (0x34,0x50), (0x40,0x54), (0xe0,0x58), (0x84,0x9c),
    (0x90,0xa0), (0xe4,0xa4), (0x44,0x5c), (0x54,0x60), (0x64,0x64), (0x74,0x68), (0x94,0xa8), (0xa4,0xac),
    (0xb4,0xb0), (0xc4,0xb4), (0x48,0x6c), (0x58,0x70), (0x68,0x74), (0x78,0x78), (0x98,0xb8), (0xa8,0xbc),
    (0xb8,0xc0), (0xc8,0xc4), (0x4c,0x7c), (0x5c,0x80), (0x6c,0x84), (0x7c,0x88), (0x9c,0xc8), (0xac,0xcc),
    (0xbc,0xd0), (0xcc,0xd4), (0x50,0x8c), (0x60,0x90), (0x70,0x94), (0x80,0x98), (0xa0,0xd8), (0xb0,0xdc),
    (0xc0,0xe0), (0xd0,0xe4), (0x10c,0xec), (0x110,0xf0), (0x194,0x174), (0x114,0xf4), (0x118,0xf8), (0x198,0x178),
    (0x11c,0xfc), (0x120,0x100), (0x124,0x104), (0x128,0x108), (0x12c,0x10c), (0x130,0x110), (0x134,0x114), (0x138,0x118),
    (0x13c,0x11c), (0x140,0x120), (0x144,0x124), (0x148,0x128), (0x14c,0x12c), (0x150,0x130), (0x154,0x134), (0x158,0x138),
    (0x15c,0x13c), (0x160,0x140), (0x164,0x144), (0x168,0x148), (0x16c,0x14c), (0x170,0x150), (0x174,0x154), (0x178,0x158),
    (0x17c,0x15c), (0x180,0x160), (0x184,0x164), (0x188,0x168), (0x18c,0x16c), (0x190,0x170), (0xe8,0x17c), (0xec,0x180),
    (0xf0,0x184), (0xf4,0x188), (0xf8,0x18c), (0xfc,0x190), (0x100,0x194), (0x1bc,0x198), (0x9d0,0x19c), (0x9d4,0x1a0),
];
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RectangleGroup { Ten, Two }
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DefaultsCollection {
    pub levels: [FloatBits; 4],
    pub colors: [ColorWord; 4],
    pub opacities: [Opacity; 2],
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PackedDefaults {
    pub levels: [RegisterWord; 4],
    pub colors: [ColorWord; 4],
    pub opacities: [Opacity; 2],
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DefaultSelector(pub u8);
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RectanglePacket {
    pub coordinates: [u16; 4],
    pub extent: RectangleExtent,
    pub level: DefaultSelector,
    pub color: DefaultSelector,
    pub opacity: DefaultSelector,
    pub reverse: u8,
}

pub fn float_to_signed(value: FloatBits) -> i32 {
    let bits = value.0;
    let exponent = (bits >> 23) & 255;
    if exponent < 127 { return 0; }
    if exponent >= 158 {
        if exponent == 255 && bits & 0x7fffff != 0 { return 0; }
        return if bits >> 31 != 0 { i32::MIN } else { i32::MAX };
    }
    let magnitude = ((bits << 8) | 0x80000000) >> (158 - exponent);
    if bits >> 31 != 0 { (magnitude as i32).wrapping_neg() } else { magnitude as i32 }
}
pub fn float_to_unsigned(value: FloatBits) -> u32 {
    let bits = value.0;
    let exponent = (bits >> 23) & 255;
    if bits >> 31 != 0 || exponent < 127 { return 0; }
    if exponent > 158 { return if exponent == 255 && bits & 0x7fffff != 0 { 0 } else { u32::MAX }; }
    ((bits << 8) | 0x80000000) >> (158 - exponent)
}
fn float_equal(a: FloatBits, b: FloatBits) -> bool {
    let a_abs = a.0 & 0x7fffffff;
    let b_abs = b.0 & 0x7fffffff;
    a_abs <= 0x7f800000 && b_abs <= 0x7f800000 && (a == b || (a_abs == 0 && b_abs == 0))
}

#[derive(Clone, Copy, Default)]
pub(crate) struct RectangleAppearance {
    pub level: FloatBits,
    pub color: ColorWord,
    pub opacity: Opacity,
}

impl RectangleInput {
    fn appearance(&self) -> RectangleAppearance {
        RectangleAppearance { level: self.level, color: self.color, opacity: self.opacity }
    }
}

impl RectangleRegisters {
    pub(crate) fn pack_coordinates(&mut self, [left, right, top, bottom]: [u16; 4]) {
        self.horizontal = coordinate_halves(self.horizontal, left, right);
        self.vertical = coordinate_halves(self.vertical, top, bottom);
    }

    pub(crate) fn copy_coordinates(&mut self, input: &Self, reversal_limit: Option<u16>) {
        self.pack_coordinates([half(input.horizontal, true), half(input.horizontal, false),
            half(input.vertical, true), half(input.vertical, false)]);
        if let Some(limit) = reversal_limit { self.reverse_vertical(limit); }
    }

    pub(crate) fn reverse_vertical(&mut self, limit: u16) {
        let left = half(self.horizontal, true) & 0xfff;
        let top = half(self.vertical, true) & 0xfff;
        replace_half(&mut self.horizontal, true, 0xfff, limit.wrapping_sub(top));
        replace_half(&mut self.vertical, true, 0xfff, limit.wrapping_sub(left));
    }
}

pub(crate) fn coordinate_halves(word: RegisterWord, high: u16, low: u16) -> RegisterWord {
    RegisterWord((word.0 & 0xf000f000) | (u32::from(high & 0xfff) << 16) | u32::from(low & 0xfff))
}

impl RectangleExtent {
    pub(crate) fn scaled(self, mode: CaptureMode, auxiliary: ConfigurationAuxiliary) -> Self {
        if mode == CaptureMode(2) && auxiliary != ConfigurationAuxiliary(0) {
            Self { width: self.width.wrapping_mul(100), height: self.height.wrapping_mul(100) }
        } else {
            self
        }
    }

    pub(crate) fn pack_into(self, word: &mut RegisterWord) {
        replace_half(word, true, 0x7ff, self.width as u16);
        replace_half(word, false, 0x7ff, self.height as u16);
    }
}

#[derive(Clone, Copy)]
pub(crate) struct RectangleSelectors {
    level: DefaultSelector,
    color: DefaultSelector,
    opacity: DefaultSelector,
}

impl DefaultsCollection {
    pub(crate) fn selectors(&self, appearance: RectangleAppearance) -> RectangleSelectors {
        RectangleSelectors {
            level: DefaultSelector(self.levels.iter().position(|&value| float_equal(appearance.level, value)).unwrap_or(4) as u8),
            color: DefaultSelector(self.colors.iter().position(|&value| value == appearance.color).unwrap_or(4) as u8),
            opacity: DefaultSelector(self.opacities.iter().position(|&value| value == appearance.opacity).unwrap_or(2) as u8),
        }
    }

    #[cfg_attr(target_arch = "arm", inline(never))]
    pub(crate) fn pack_into(&self, saved: &mut SavedRegisters) {
        pack_saved_defaults(saved, &PackedDefaults {
            levels: self.levels.map(|value| RegisterWord(float_to_unsigned(value))),
            colors: self.colors,
            opacities: self.opacities,
        });
    }
}

/// Returns -30 on capacity exhaustion, preserving values collected before the failure.
pub fn collect_defaults(state: &EngineState, alternate_masks: bool, packet: &mut DefaultsCollection) -> i32 {
    let mask = if alternate_masks { state.input.rectangle_mask } else { state.saved.rectangle_mask };
    collect_appearances(
        mask,
        state.input.ten_records.iter().map(RectangleInput::appearance),
        state.input.two_records.iter().map(RectangleInput::appearance),
        packet,
    )
}

pub(crate) fn collect_appearances(
    mask: RegisterWord,
    ten: impl Iterator<Item = RectangleAppearance>,
    two: impl Iterator<Item = RectangleAppearance>,
    packet: &mut DefaultsCollection,
) -> i32 {
    let (mut levels, mut colors, mut opacities) = (0, 0, 0);
    for (bit, record) in (0..10).zip(ten).chain((16..18).zip(two)) {
        if mask.0 & (1 << bit) == 0 { continue; }
        if !packet.levels.iter().take(levels).any(|&value| float_equal(value, record.level)) {
            let Some(slot) = packet.levels.get_mut(levels) else { return -30; };
            *slot = record.level;
            levels += 1;
        }
        if !packet.colors.iter().take(colors).any(|&value| value == record.color) {
            let Some(slot) = packet.colors.get_mut(colors) else { return -30; };
            *slot = record.color;
            colors += 1;
        }
        if !packet.opacities.iter().take(opacities).any(|&value| value == record.opacity) {
            let Some(slot) = packet.opacities.get_mut(opacities) else { return -30; };
            *slot = record.opacity;
            opacities += 1;
        }
    }
    0
}
fn replace_half(word: &mut RegisterWord, high: bool, mask: u16, value: u16) {
    let shift = if high { 16 } else { 0 };
    let mask = (mask as u32) << shift;
    word.0 = (word.0 & !mask) | (((value as u32) << shift) & mask);
}
fn half(word: RegisterWord, high: bool) -> u16 { (word.0 >> if high { 16 } else { 0 }) as u16 }
pub fn pack_defaults(state: &mut EngineState, packet: &PackedDefaults) {
    pack_saved_defaults(&mut state.saved, packet);
}

fn pack_saved_defaults(saved: &mut SavedRegisters, packet: &PackedDefaults) {
    saved.default_opacities.0 = (saved.default_opacities.0 & 0xffff0000)
        | packet.opacities[0].0.min(128) as u32 | ((packet.opacities[1].0.min(128) as u32) << 8);
    for item in 0..4 {
        replace_half(&mut saved.default_levels[item / 2], item % 2 != 0, 0x7ff, packet.levels[item].0 as u16);
        saved.default_colors[item] = RegisterWord(packet.colors[item].0);
    }
}
pub fn pack_rectangle(state: &mut EngineState, group: RectangleGroup, item: usize, packet: &RectanglePacket) -> i32 {
    let (rectangle, reverse) = match group {
        RectangleGroup::Ten if item < 10 => (&mut state.input.ten_rectangles[item], &mut state.input.ten_reverse[item]),
        RectangleGroup::Two if item < 2 => (&mut state.input.two_rectangles[item], &mut state.input.two_reverse[item]),
        _ => return -30,
    };
    rectangle.pack_coordinates(packet.coordinates);
    *reverse = packet.reverse;
    state.saved.pack_selectors(group, item, RectangleSelectors {
        level: packet.level,
        color: packet.color,
        opacity: packet.opacity,
    });
    if group == RectangleGroup::Two {
        state.saved.pack_extent(item, packet.extent);
    }
    0
}

impl SavedRegisters {
    pub(crate) fn pack_selectors(&mut self, group: RectangleGroup, item: usize, selectors: RectangleSelectors) {
        let (bit, shift) = match group {
            RectangleGroup::Ten => (item, item * 2),
            RectangleGroup::Two => (16 + item, 24 + item * 2),
        };
        self.opacity_selectors.0 = (self.opacity_selectors.0 & !(1 << bit)) | ((selectors.opacity.0 as u32) << bit);
        self.color_selectors.0 = (self.color_selectors.0 & !(3 << shift)) | ((selectors.color.0 as u32) << shift);
        self.level_selectors.0 = (self.level_selectors.0 & !(3 << shift)) | ((selectors.level.0 as u32) << shift);
    }

    pub(crate) fn pack_extent(&mut self, item: usize, extent: RectangleExtent) {
        extent.pack_into(&mut self.two_extents[item]);
    }

    pub(crate) fn reversal_limit(&self) -> u16 { (half(self.extent, true) & 0xfff) + 1 }
}

fn prepare(state: &mut EngineState, options: CommitOptions) {
    let mut defaults = DefaultsCollection::default();
    let _ = collect_defaults(state, options.alternate_masks, &mut defaults);
    defaults.pack_into(&mut state.saved);
    for list in 0..2 {
        let (group, count) = if list == 0 { (RectangleGroup::Ten, 10) } else { (RectangleGroup::Two, 2) };
        for item in 0..count {
            let record = if group == RectangleGroup::Ten { state.input.ten_records[item] } else { state.input.two_records[item] };
            let selectors = defaults.selectors(record.appearance());
            let packet = RectanglePacket {
                coordinates: record.coordinates.map(|value| float_to_signed(value) as u16),
                extent: record.extent.scaled(state.runtime.mode, state.runtime.auxiliary),
                level: selectors.level,
                color: selectors.color,
                opacity: selectors.opacity,
                reverse: record.reverse,
            };
            let _ = pack_rectangle(state, group, item, &packet);
        }
    }
    state.saved.geometry_control = state.input.geometry_control;
    let limit = state.saved.reversal_limit();
    for list in 0..2 {
        let (inputs, saved, reverses) = if list == 0 {
            (&state.input.ten_rectangles[..], &mut state.saved.ten_rectangles[..], &state.input.ten_reverse[..])
        } else {
            (&state.input.two_rectangles[..], &mut state.saved.two_rectangles[..], &state.input.two_reverse[..])
        };
        for ((input, saved), &reverse) in inputs.iter().zip(saved).zip(reverses) {
            saved.copy_coordinates(input, (options.reverse_vertical && reverse != 0).then_some(limit));
        }
    }
    state.saved.origin = state.input.origin;
    for (plane, &origin) in state.saved.primary_planes.iter_mut().zip(&state.input.primary_origins) {
        plane.origin = origin;
    }
    for (plane, &origin) in state.saved.secondary_planes.iter_mut().zip(&state.input.secondary_origins) {
        plane.origin = origin;
    }
    adjust_origins(&mut state.saved, state.input.vertical_offset, state.input.horizontal_offset, options.reverse_vertical);
}

pub(crate) fn adjust_origins(saved: &mut SavedRegisters, vertical: CoordinateOffset, horizontal: CoordinateOffset, reverse_vertical: bool) {
    if reverse_vertical { saved.geometry_control.0 ^= 1; }
    let flags = saved.geometry_control.0 as u8;
    if flags & 1 != 0 {
        let value = half(saved.origin, true).wrapping_add(vertical.0 as u16);
        replace_half(&mut saved.origin, true, 0x3fff, value);
    }
    if flags & 2 != 0 {
        let value = half(saved.origin, false).wrapping_add(horizontal.0 as u16);
        replace_half(&mut saved.origin, false, 0x3fff, value);
    }
    if vertical.0 == 0 && horizontal.0 == 0 { return; }
    for group in 0..2 {
        let planes = if group == 0 { &mut saved.primary_planes } else { &mut saved.secondary_planes };
        let shift = if group == 0 { (saved.format.0 >> 4) & 3 } else { (saved.format.0 >> 8) & 3 };
        for plane in planes {
            if flags & (1 << (2 + group * 2)) != 0 {
                let value = half(plane.origin, true).wrapping_add(vertical.0 as u16);
                replace_half(&mut plane.origin, true, 0x3fff, value);
            }
            if flags & (1 << (3 + group * 2)) != 0 {
                let value = half(plane.origin, false).wrapping_add((horizontal.0 >> shift) as u16);
                replace_half(&mut plane.origin, false, 0x3fff, value);
            }
        }
    }
}
fn register(engine: Engine, offset: u16) -> Register { Register { engine, bank: Bank::Scanout, offset } }
pub(crate) fn visit_registers(engine: Engine, saved: &mut SavedRegisters, mut visit: impl FnMut(&mut RegisterWord, u16)) {
    macro_rules! fields { ($($field:ident => $offset:expr),+ $(,)?) => { $(visit(&mut saved.$field, $offset);)+ }; }
    #[cfg(not(feature = "defect_register_order"))] fields!(control=>0, geometry_control=>4, format=>8, timing=>12, extent=>16, sync=>20); #[cfg(feature = "defect_register_order")] { fields!(geometry_control=>4, control=>0); fields!(format=>8, timing=>12, extent=>16, sync=>20); }
    if engine == Engine::One { visit(&mut saved.engine_one_control, 0x18); }
    fields!(window_start=>0x1c, window_end=>0x20, output_start=>0x38, output_end=>0x3c,
        horizontal_scale=>0x88, vertical_scale=>0x8c, origin=>0x24, crop_start=>0x28,
        crop_end=>0x2c, crop_step=>0x30, auxiliary_start=>0xd4, auxiliary_end=>0xd8,
        auxiliary_step=>0xdc, output_control=>0x34, plane_control=>0x40, auxiliary_control=>0xe0,
        primary_control=>0x84, secondary_control=>0x90, overlay_control=>0xe4);
    for item in 0..4 {
        for list in 0..2 {
            let (plane, base) = if list == 0 { (&mut saved.primary_planes[item], 0x44) } else { (&mut saved.secondary_planes[item], 0x94) };
            let offset = base + item as u16 * 4;
            visit(&mut plane.origin, offset);
            visit(&mut plane.layout, offset + 0x10);
            visit(&mut plane.stride, offset + 0x20);
            visit(&mut plane.address, offset + 0x30);
        }
    }
    for item in 0..2 {
        visit(&mut saved.two_rectangles[item].horizontal, 0x10c + item as u16 * 8);
        visit(&mut saved.two_rectangles[item].vertical, 0x110 + item as u16 * 8);
        visit(&mut saved.two_extents[item], 0x194 + item as u16 * 4);
    }
    for item in 0..10 {
        visit(&mut saved.ten_rectangles[item].horizontal, 0x11c + item as u16 * 8);
        visit(&mut saved.ten_rectangles[item].vertical, 0x120 + item as u16 * 8);
    }
    visit(&mut saved.default_levels[0], 0x16c);
    visit(&mut saved.default_levels[1], 0x170);
    visit(&mut saved.level_selectors, 0x174);
    for (item, word) in saved.default_colors.iter_mut().enumerate() { visit(word, 0x178 + item as u16 * 4); }
    fields!(color_selectors=>0x188, default_opacities=>0x18c, opacity_selectors=>0x190);
    visit(&mut saved.rectangle_mask, 0x108);
    fields!(overlay_start=>0xe8, overlay_end=>0xec, overlay_step=>0xf0, overlay_format=>0xf4,
        overlay_address=>0xf8, overlay_stride=>0xfc, overlay_enable=>0x100,
        interrupt_control=>0x1bc, interrupt_start=>0x9d0, interrupt_end=>0x9d4);
}
pub fn commit(engine: Engine, state: &mut EngineState, options: CommitOptions, hardware: &mut impl Hardware, callbacks: &mut impl CompletionCallbacks) {
    apply(engine, state, options, hardware, callbacks);
    drain(engine, &mut state.runtime, callbacks);
}
/// The pending branch: prepare the saved image and write it under the register map.
pub fn apply(engine: Engine, state: &mut EngineState, options: CommitOptions, hardware: &mut impl Hardware, callbacks: &mut impl CompletionCallbacks) {
    if state.runtime.pending == CommitPending(1) {
        state.runtime.pending = CommitPending(0);
        prepare(state, options);
        callbacks.prepared(engine, state);
        write_saved(engine, &mut state.saved, hardware);
    }
}

#[cfg_attr(target_arch = "arm", inline(never))]
pub(crate) fn write_saved(engine: Engine, saved: &mut SavedRegisters, hardware: &mut impl Hardware) {
    visit_registers(engine, saved, |word, offset| hardware.write(register(engine, offset), word.0));
}
/// Drains the first then the second completion list, clearing each set slot before its call.
pub fn drain(engine: Engine, runtime: &mut RuntimeState, callbacks: &mut impl CompletionCallbacks) {
    for list in 0..2 {
        let secondary = list == 1;
        for item in 0..6 {
            let slot = if secondary { &mut runtime.secondary_callbacks[item] } else { &mut runtime.completion_callbacks[item] };
            if let Some(callback) = slot.take() {
                let list = if secondary { CompletionList::Second } else { CompletionList::First };
                callbacks.call(callback, CompletionSlot { list, index: item }, engine, runtime);
            }
        }
    }
}
pub fn commit_zero(state: &mut EngineState, options: CommitOptions, hardware: &mut impl Hardware, callbacks: &mut impl CompletionCallbacks) { commit(Engine::Zero, state, options, hardware, callbacks); }
pub fn commit_one(state: &mut EngineState, options: CommitOptions, hardware: &mut impl Hardware, callbacks: &mut impl CompletionCallbacks) { commit(Engine::One, state, options, hardware, callbacks); }
/// Ports stock `display_capture` 0x6c926c in place: the runtime words and the saved image are read and written
/// through `storage`. The first capture zeroes the runtime, resets the bank, reads `CAPTURE_WORDS` into the saved
/// image and registers the engine's commit; a later one with a new configuration only stores it.
pub fn capture(engine: Engine, configuration: CaptureConfiguration, storage: &mut impl Storage, hardware: &mut impl Hardware, registration: &mut impl Registration) -> i32 {
    let count = storage.read(Field::Initialized).0 as u8;
    let first = count == 0;
    if !first && storage.read(Field::CaptureMode).0 == configuration.mode.0 && storage.read(Field::CaptureSelector).0 == configuration.selector.0
        && storage.read(Field::CaptureAuxiliary).0 == configuration.auxiliary.0 { return 0; }
    if first { for index in 0..RUNTIME_WORDS { storage.write(Field::RuntimeWord(RuntimeIndex(index)), FieldBits(0)); } }
    let mode = if first && configuration.mode == CaptureMode(0) { if engine == Engine::One { 1 } else { 3 } } else { configuration.mode.0 };
    storage.write(Field::CaptureMode, FieldBits(mode));
    storage.write(Field::CaptureSelector, FieldBits(configuration.selector.0));
    storage.write(Field::CaptureAuxiliary, FieldBits(configuration.auxiliary.0));
    let mut result = 0;
    if first {
        crate::timing::reset(engine, hardware);
        for &(offset, saved) in &CAPTURE_WORDS {
            if offset == 0x18 && engine == Engine::Zero { continue; }
            storage.write(Field::SavedWord(SavedOffset(saved)), FieldBits(hardware.read(register(engine, offset))));
        }
        let control = Field::SavedWord(SavedOffset(0));
        storage.write(control, FieldBits(storage.read(control).0 | 6));
        result = registration.register_commit(engine);
    }
    storage.write(Field::Initialized, FieldBits(u32::from(count.wrapping_add(1))));
    result
}
