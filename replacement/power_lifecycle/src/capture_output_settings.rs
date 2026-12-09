//! Portable ordinary capture-output selection and snapshot policy.
//! The capture input refresh's property projections and mode availability
//! remain supplied services; the RAW-only cache rule and snapshot order are
//! shared with the existing capture-initialization helpers.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectiveCode(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputProperty { Size, Quality, Aspect, FileType }

impl OutputProperty {
    pub const fn property_id(self) -> u16 {
        match self { Self::Size => 0xf6, Self::Quality => 0xfa, Self::Aspect => 0xf9, Self::FileType => 0x1d }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputField { Size, Quality, Aspect }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputTuple {
    pub size: EffectiveCode,
    pub quality: EffectiveCode,
    pub aspect: EffectiveCode,
}

impl OutputTuple {
    pub const fn read(&self, field: OutputField) -> EffectiveCode {
        match field { OutputField::Size => self.size, OutputField::Quality => self.quality, OutputField::Aspect => self.aspect }
    }
    pub fn write(&mut self, field: OutputField, value: EffectiveCode) {
        match field { OutputField::Size => self.size = value, OutputField::Quality => self.quality = value, OutputField::Aspect => self.aspect = value }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputInput {
    pub output: OutputTuple,
    pub file_type: EffectiveCode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnsupportedOutput {
    FileType(EffectiveCode),
    Quality(EffectiveCode),
    Size(EffectiveCode),
    Aspect(EffectiveCode),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OrdinaryJpegOutput {
    input: OutputInput,
    dimensions: (u32, u32),
}
impl OrdinaryJpegOutput {
    pub fn input(self) -> OutputInput { self.input }
    pub fn dimensions(self) -> (u32, u32) { self.dimensions }
}

impl OutputInput {
    /// Final JPEG dimensions: FUJIFILM X-M1 Owner's Manual BL03801-100,
    /// Specifications (PDF p.139). Effective size/aspect codes, not sensor
    /// or intermediate geometry, determine the ordinary JPEG contract.
    pub fn ordinary_jpeg(self) -> Result<OrdinaryJpegOutput, UnsupportedOutput> {
        if self.file_type != EffectiveCode(0) { return Err(UnsupportedOutput::FileType(self.file_type)); }
        if !matches!(self.output.quality.0, 0 | 1) { return Err(UnsupportedOutput::Quality(self.output.quality)); }
        let sizes = match self.output.size.0 {
            0 => [(4896, 3264), (4896, 2760), (3264, 3264)],
            1 => [(3456, 2304), (3456, 1944), (2304, 2304)],
            2 => [(2496, 1664), (2496, 1408), (1664, 1664)],
            _ => return Err(UnsupportedOutput::Size(self.output.size)),
        };
        let aspect = match self.output.aspect.0 {
            1..=3 => self.output.aspect.0 as usize - 1,
            _ => return Err(UnsupportedOutput::Aspect(self.output.aspect)),
        };
        Ok(OrdinaryJpegOutput { input: self, dimensions: sizes[aspect] })
    }

    fn write(&mut self, property: OutputProperty, code: EffectiveCode) {
        match property {
            OutputProperty::Size => self.output.size = code,
            OutputProperty::Quality => self.output.quality = code,
            OutputProperty::Aspect => self.output.aspect = code,
            OutputProperty::FileType => self.file_type = code,
        }
    }
}

/// Effective values, projected independently from the committed properties.
pub trait EffectiveSettings {
    fn effective(&mut self, property: OutputProperty) -> Option<EffectiveCode>;
}

/// The capture mode's availability and preferred-value service.
pub trait ModeAvailability {
    fn available(&mut self, property: OutputProperty, candidate: EffectiveCode) -> bool;
    fn preferred(&mut self, property: OutputProperty) -> Option<EffectiveCode>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MissingProjection(pub OutputProperty);

/// On rejection, leave the input unchanged if no preferred value exists.
pub fn select_available(candidate: EffectiveCode, available: bool, preferred: impl FnOnce() -> Option<EffectiveCode>) -> Option<EffectiveCode> {
    (if available { Some(candidate) } else { preferred() }).filter(|code| code.0 != 0x7fff_ffff)
}

/// In RAW-only mode the cached tuple is restored before size availability.
/// The restoration also replaces working quality and aspect.
pub fn size_candidate(committed_size: EffectiveCode, file_type: EffectiveCode, restore_cached: impl FnOnce() -> EffectiveCode) -> EffectiveCode {
    if file_type == EffectiveCode(1) { restore_cached() } else { committed_size }
}

fn select(property: OutputProperty, candidate: EffectiveCode, availability: &mut impl ModeAvailability) -> Option<EffectiveCode> {
    let available = availability.available(property, candidate);
    select_available(candidate, available, || availability.preferred(property))
}

/// Ordinary still-capture output fields in their refresh order. Special-mode
/// aspect derivations, later non-ordinary output fields and mode tables are
/// outside this application projection.
pub fn refresh_ordinary(input: &mut OutputInput, cached: OutputTuple, settings: &mut impl EffectiveSettings, availability: &mut impl ModeAvailability) -> Result<(), MissingProjection> {
    for property in [OutputProperty::Aspect, OutputProperty::Quality, OutputProperty::FileType] {
        let candidate = settings.effective(property).ok_or(MissingProjection(property))?;
        if let Some(code) = select(property, candidate, availability) { input.write(property, code); }
    }
    let property = OutputProperty::Size;
    let size = settings.effective(property).ok_or(MissingProjection(property))?;
    let candidate = size_candidate(size, input.file_type, || {
        input.output = cached;
        input.output.size
    });
    if let Some(code) = select(property, candidate, availability) { input.write(property, code); }
    Ok(())
}

/// Snapshot the actual working size, quality and aspect, in that order.
/// This operation does not mark a change or consult the committed settings.
pub fn snapshot_output(mut read: impl FnMut(OutputField) -> EffectiveCode, mut write: impl FnMut(OutputField, EffectiveCode)) {
    for field in [OutputField::Size, OutputField::Quality, OutputField::Aspect] {
        write(field, read(field));
    }
}
