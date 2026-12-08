//! Ordinary IMAGE QUALITY row admission and direct property-write projection.
//! Source: x70view 55436fc85c0560dd252b0410af6f2427fe198cd3,
//! app/settings/availability.c:1195,3313; reports/custom-settings.md §7
//! and reports/settings-byte-map-150.md. The dependent refresh, marker,
//! size/quality family and shared tail of the stock arm remain retained.

use menu_engine::state::RowState;
use menu_value::{self as value, ChoiceCode, Column, ConversionMode, PropertyId, PropertyWrite, RowToken, Settings};

pub const QUALITY: PropertyId = PropertyId::new(0xfa);
pub const FILE_TYPE: PropertyId = PropertyId::new(0x1d);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum QualityRow { Fine = 0, Normal = 1, FineRaw = 2, NormalRaw = 3, Raw = 4 }

impl QualityRow {
    pub const fn parse(token: RowToken) -> Option<Self> {
        match token.get() {
            0 => Some(Self::Fine), 1 => Some(Self::Normal), 2 => Some(Self::FineRaw),
            3 => Some(Self::NormalRaw), 4 => Some(Self::Raw), _ => None,
        }
    }
    pub const fn token(self) -> RowToken { RowToken::new(self as u32) }
    pub const fn file_type(self) -> FileType {
        match self {
            Self::Fine | Self::Normal => FileType::Jpeg,
            Self::FineRaw | Self::NormalRaw => FileType::Both,
            Self::Raw => FileType::Raw,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum FileType { Jpeg = 0, Raw = 1, Both = 2 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeCode(pub u32);

/// No mode matrix is implied; these are the ordinary availability queries.
pub trait Availability {
    fn file_type_available(&mut self, mode: ModeCode, file_type: FileType) -> bool;
    /// The parent row `(5, 0x3e)`.
    fn parent_status(&mut self) -> RowState;
}

/// The quality-row status arm. Parent navigation is a separate admission:
/// parent status 3 does not map to row status 3 here.
pub fn row_status(mode: ModeCode, row: QualityRow, services: &mut impl Availability) -> RowState {
    let file_type = row.file_type();
    let available = file_type == FileType::Jpeg || services.file_type_available(mode, file_type);
    if !available || mode.0 == 0x2c { return RowState::HIDDEN; }
    if services.parent_status() == RowState::DISABLED || services.parent_status() == RowState::VARIANT {
        RowState::DISABLED
    } else {
        RowState::OFFERED
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdmissionRefusal { UnofferedRow(RowToken), ParentUnavailable(RowState), RowUnavailable(RowState) }

/// A typed post whose row has passed ordinary parent and row admission. This
/// does not run the retained dispatcher or any effects of the full quality arm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdmittedPost(QualityRow);
impl AdmittedPost {
    pub const fn property(self) -> PropertyId { QUALITY }
    pub const fn token(self) -> RowToken { self.0.token() }
}

pub fn admit(mode: ModeCode, parent_navigation: RowState, token: RowToken, services: &mut impl Availability) -> Result<AdmittedPost, AdmissionRefusal> {
    let row = QualityRow::parse(token).ok_or(AdmissionRefusal::UnofferedRow(token))?;
    // The owned engine admits only row states below DISABLED.
    if parent_navigation.raw() >= RowState::DISABLED.raw() {
        return Err(AdmissionRefusal::ParentUnavailable(parent_navigation));
    }
    let status = row_status(mode, row, services);
    if status.raw() >= RowState::DISABLED.raw() { return Err(AdmissionRefusal::RowUnavailable(status)); }
    Ok(AdmittedPost(row))
}

/// The direct assignments only, in source order. Neither assignment is a
/// promise of persistence or an atomic update with the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirectWrites([PropertyWrite; 2]);
impl DirectWrites {
    pub fn writes(&self) -> &[PropertyWrite; 2] { &self.0 }
    pub fn write_to(&self, settings: &mut impl Settings) {
        for write in &self.0 { settings.write(write.property, write.value); }
    }
}

fn resolve_code(tables: &value::ValueTables, property: PropertyId, input: u32, mode: ConversionMode) -> Result<ChoiceCode, value::Refusal> {
    let rows = tables.conversion(property).ok_or(value::Refusal::MissingTable(property))?;
    value::convert(rows, input, mode, Column::Stored).ok_or(value::Refusal::NoConversion { property, value: input, mode })
}

pub fn resolve_direct(tables: &value::ValueTables, admitted: AdmittedPost) -> Result<DirectWrites, value::Refusal> {
    let row = admitted.0;
    let quality = resolve_code(tables, QUALITY, row.token().get(), ConversionMode::Ordinal)?;
    let file_type = resolve_code(tables, FILE_TYPE, row.file_type() as u32, ConversionMode::Effective)?;
    Ok(DirectWrites([
        PropertyWrite { property: QUALITY, value: quality },
        PropertyWrite { property: FILE_TYPE, value: file_type },
    ]))
}
