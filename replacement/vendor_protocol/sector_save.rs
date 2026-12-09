#![no_std]

use core::borrow::BorrowMut;
use menu_value::{convert, Column, ConversionMode, PropertyId, ValueTables};
use xm1_dcf_numbering::numbering::{advance_written_pair, allocate_pair, first_group_pair, merge_profile, scanned_pair, Pair, Status, WrittenPairPort};
use xm1_develop_save::{self as develop, SaveRequest, Services};
use xm1_save_file_machine::machine::{FileReply, OpenMode, SaveSession, SaveWorker, WorkerCompletion, MAX_SCATTER_SEGMENTS};
use xm1_save_portable::{contract::{DescriptorBank, RawStatus, StorageVariant}, session::{SessionContext, SessionError}};
use xm1_property_service::{self as property, ReadMode};
use xm1_settings_storage_core::{ProfileSelection, SettingsBank, SettingsConfiguration, SettingsStorage};
use xm1_settings_storage_core::mirror::{HeaderBackupDriver, NumberField, NumberFieldOutcome, SharedBacking};
use xm1_vendor_protocol::filesystem_catalog::{Catalog, CatalogError, Drive, EntryFilter, EntryName, MediaPath, Pattern};
use xm1_vendor_protocol::filesystem_file_cpu::FileHandle;
use xm1_vendor_protocol::filesystem_runtime::SectorIo;
use xm1_vendor_protocol::filesystem_worker::{SectorFileWorker, WorkerReply, completion::MediaReport};

pub mod frame_number_delivery;
pub mod mounted_application;

pub use xm1_dcf_numbering::numbering::Pair as NumberPair;

pub mod capture_save;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectorSaveError {
    Catalog(CatalogError),
    ReleaseUnavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumberingError {
    Catalog(CatalogError),
    AmbiguousInventory,
    InvalidProfile,
    Decision(Status),
    OutstandingSave,
    UnselectedPath,
    UnsupportedRequest,
    InvalidScatter,
    UnsupportedVariant,
}
impl From<CatalogError> for NumberingError {
    fn from(error: CatalogError) -> Self { Self::Catalog(error) }
}

/// Application profile service for the established ordinary naming group (zero).
/// Reset is a setting-change operation, not a save operation.
pub trait NumberProfile {
    fn read(&mut self, drive: Drive) -> Pair;
    fn write(&mut self, drive: Drive, pair: Pair);
    fn reset(&mut self);
}

/// The source-established settings-header profile, shared by all drives.
/// Each setter reports its own acceptance and backup driver observations
/// separately from file close, task bookkeeping and any durability claim.
pub struct HeaderNumberProfile<'b, 'a, D, R> {
    backing: &'b mut SharedBacking<'a, D>,
    report: R,
}
impl<'b, 'a, D: HeaderBackupDriver, R: FnMut(NumberField, NumberFieldOutcome)> HeaderNumberProfile<'b, 'a, D, R> {
    pub fn new(backing: &'b mut SharedBacking<'a, D>, report: R) -> Self {
        Self { backing, report }
    }

    fn set(&mut self, field: NumberField) -> bool {
        let outcome = self.backing.set_number(field);
        (self.report)(field, outcome);
        outcome.accepted()
    }
}

fn read_header_pair<D: HeaderBackupDriver>(backing: &SharedBacking<'_, D>) -> Pair {
    let numbers = backing.read_numbers();
    Pair { directory: numbers.directory, file: numbers.file }
}
impl<D: HeaderBackupDriver, R: FnMut(NumberField, NumberFieldOutcome)> NumberProfile for HeaderNumberProfile<'_, '_, D, R> {
    fn read(&mut self, _: Drive) -> Pair {
        read_header_pair(self.backing)
    }

    fn write(&mut self, _: Drive, pair: Pair) {
        self.set(NumberField::Directory(pair.directory));
        self.set(NumberField::File(pair.file));
    }

    fn reset(&mut self) {
        if self.set(NumberField::Directory(100)) {
            self.set(NumberField::File(0));
        }
    }
}

#[cfg(test)]
#[path = "sector_save_tests.rs"]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameNumber { Continuous, Renew }

impl FrameNumber {
    pub const PROPERTY: PropertyId = PropertyId::new(0x08);

    /// Ordinary FRAME NO uses the configuration column, not the stored or
    /// effective column. Read the loaded active setting without any header effect.
    pub fn from_settings<B, C: SettingsConfiguration>(
        settings: &SettingsStorage<'_, B>, configuration: &C, tables: &ValueTables,
    ) -> Option<Self> {
        let id = property::PropertyId::decode(u32::from(Self::PROPERTY.get())).unwrap();
        let stored = property::read_property(settings, configuration, id, SettingsBank::Active,
            ReadMode::Live, ProfileSelection::Current).get();
        match convert(tables.conversion(Self::PROPERTY)?, stored, ConversionMode::Stored, Column::Column1)?.get() {
            1 => Some(Self::Continuous),
            0 => Some(Self::Renew),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeChange { Unchanged, Applied }

/// DCF basename reservation. The facade descriptor decides the extension at Create.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectedPath {
    pair: Pair,
    text: [u8; 25],
}
impl SelectedPath {
    fn new(drive: Drive, pair: Pair) -> Self {
        let mut text = *b"A:/DCIM/100_FUJI/DSCF0001";
        text[0] = drive.byte();
        decimal(&mut text[8..11], pair.directory);
        decimal(&mut text[21..25], pair.file);
        Self { pair, text }
    }
    pub fn pair(&self) -> Pair { self.pair }
    pub fn base(&self) -> &str { core::str::from_utf8(&self.text).unwrap() }
    fn member_name(&self, extension: &[u8; 4]) -> [u8; 29] {
        let mut text = [0; 29];
        text[..25].copy_from_slice(&self.text);
        text[25..].copy_from_slice(extension);
        text
    }
}

fn decimal(bytes: &mut [u8], mut number: u16) {
    for byte in bytes.iter_mut().rev() {
        *byte = b'0' + (number % 10) as u8;
        number /= 10;
    }
}
fn number(units: &[u16]) -> Option<u16> {
    units.iter().try_fold(0, |value, &unit| {
        (48..=57).contains(&unit).then(|| value * 10 + unit - 48)
    })
}
fn ascii_matches(units: &[u16], text: &[u8]) -> bool {
    units.len() == text.len() && units.iter().zip(text).all(|(&unit, &byte)|
        u8::try_from(unit).is_ok_and(|ch| ch.eq_ignore_ascii_case(&byte)))
}

fn numbered_file(name: &[u16]) -> Option<u16> {
    if name.len() < 8 || (name.len() > 8 && name[8] != u16::from(b'.')) { return None; }
    number(&name[4..8])
}

fn preflight_group<I: SectorIo>(catalog: &mut Catalog<'_, I>, selected: &SelectedPath) -> Result<(), NumberingError> {
    let dcim = MediaPath::dcim(catalog.current_drive());
    let folder = &selected.text[8..16];
    let mut present = false;
    {
        let mut scan = catalog.scan(&dcim, Pattern::all(), EntryFilter::All)?;
        while let Some(entry) = scan.next()? {
            let name = entry.name.units();
            if name.len() != 8 || number(&name[..3]) != Some(selected.pair.directory) { continue; }
            if present || !entry.attributes.directory() || !ascii_matches(name, folder) {
                return Err(NumberingError::AmbiguousInventory);
            }
            present = true;
        }
    }
    if present {
        let path = dcim.join(&EntryName::parse(core::str::from_utf8(folder).unwrap())?)?;
        let mut scan = catalog.scan(&path, Pattern::all(), EntryFilter::All)?;
        while let Some(entry) = scan.next()? {
            if numbered_file(entry.name.units()) == Some(selected.pair.file) {
                return Err(NumberingError::Catalog(CatalogError::AlreadyExists));
            }
        }
    }
    Ok(())
}

struct Inventory {
    counter: Pair,
    maximum: u32,
    first_exists: bool,
}

/// Only the ordinary `_FUJI` / DSCF naming group is supported. JPEG and RAF
/// entries contribute their file number to the folder maximum, including RAW-only
/// captures. Refuse other numbered folders and unqualified file kinds; this
/// does not decide paired-file capture order or other groups' ownership.
fn inventory<I: SectorIo>(catalog: &mut Catalog<'_, I>) -> Result<Inventory, NumberingError> {
    let dcim = MediaPath::dcim(catalog.current_drive());
    let mut folders = [false; 900];
    {
        let mut scan = catalog.scan(&dcim, Pattern::all(), EntryFilter::All)?;
        while let Some(entry) = scan.next()? {
            let name = entry.name.units();
            if name.len() != 8 { continue; }
            let Some(directory @ 100..=999) = number(&name[..3]) else { continue; };
            let present = &mut folders[usize::from(directory - 100)];
            if *present || !entry.attributes.directory() || !ascii_matches(&name[3..], b"_FUJI") {
                return Err(NumberingError::AmbiguousInventory);
            }
            *present = true;
        }
    }
    let mut counter = Pair { directory: 0, file: 0 };
    for (index, &present) in folders.iter().enumerate() {
        if !present { continue; }
        let directory = index as u16 + 100;
        let mut name = *b"100_FUJI";
        decimal(&mut name[..3], directory);
        let path = dcim.join(&EntryName::parse(core::str::from_utf8(&name).unwrap())?)?;
        let mut scan = catalog.scan(&path, Pattern::all(), EntryFilter::All)?;
        let mut highest = 0;
        while let Some(entry) = scan.next()? {
            let name = entry.name.units();
            let Some(file) = numbered_file(name) else { continue; };
            let extension = &name[8..];
            if entry.attributes.directory() || !ascii_matches(&name[..4], b"DSCF")
                || !(ascii_matches(extension, b".JPG") || ascii_matches(extension, b".RAF")) {
                return Err(NumberingError::AmbiguousInventory);
            }
            highest = highest.max(file);
        }
        // A created but still empty folder has a counter of (folder, 0).
        counter = Pair { directory, file: highest };
    }
    Ok(Inventory { counter, maximum: u32::from(counter.directory), first_exists: folders[0] })
}

/// Numbering state that survives an application service borrowing the mounted
/// worker and profile separately for each operation. Reservation and applied
/// mode are private; borrowing another facade cannot replace either.
pub struct NumberedSaveState {
    mode: FrameNumber,
    known: Pair,
    pending: Option<SelectedPath>,
}
impl NumberedSaveState {
    fn new(mode: FrameNumber) -> Self {
        Self { mode, known: Pair { directory: 0, file: 0 }, pending: None }
    }
    fn owner<'w, 'a, I: SectorIo, P: NumberProfile>(&'w mut self, worker: &'w mut SectorFileWorker<'a, I>,
        profile: &'w mut P) -> NumberedSaveOwner<'w, 'a, I, P, &'w mut Self> {
        NumberedSaveOwner { worker, profile, state: self }
    }
}

fn valid_member_scatter(mut lengths: impl ExactSizeIterator<Item = usize>) -> bool {
    (1..=MAX_SCATTER_SEGMENTS).contains(&lengths.len()) && lengths.try_fold(0u32, |total, len| {
        let len = u32::try_from(len).ok().filter(|&len| len != 0)?;
        total.checked_add(len)
    }).is_some()
}

pub struct PreparedMember<'data, 'context, C> {
    pub buffers: &'data [&'data [u8]],
    pub context: &'context mut C,
    pub variant: StorageVariant,
    pub cached_status: RawStatus,
}
impl<C> PreparedMember<'_, '_, C> {
    pub(crate) fn validate(&self) -> Result<(), NumberingError> {
        if !valid_member_scatter(self.buffers.iter().map(|buffer| buffer.len())) {
            return Err(NumberingError::InvalidScatter);
        }
        if self.variant != StorageVariant::Direct { return Err(NumberingError::UnsupportedVariant); }
        Ok(())
    }
}

pub struct PreparedMemberOutcome<'data> {
    pub session: SaveSession<'data, FileHandle>,
    pub result: Result<i32, SessionError<SectorSaveError>>,
}
impl PreparedMemberOutcome<'_> {
    pub(crate) fn written(&self, expected: &[u8; 29]) -> bool {
        self.result == Ok(0) && self.session.result() == Some(0)
            && self.session.saved_path().map(str::as_bytes) == Some(expected.as_slice())
            && matches!(self.session.last_completion(), Some(WorkerCompletion::Closed(reply)) if reply.status == 0)
            && !self.session.cancel_finished() && self.session.fault().is_none()
            && !self.session.registered() && self.session.handle().is_none()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreparedPairState {
    Complete,
    /// Incomplete operation with no retained registration or handle.
    /// The actual member outcomes describe any written path; no rollback is implied.
    Incomplete,
    /// At least one member has unresolved ownership on this mounted worker.
    Outstanding,
}

pub struct PreparedPairOutcome<'data> {
    pub pair: NumberPair,
    pub primary: PreparedMemberOutcome<'data>,
    pub raw: Option<PreparedMemberOutcome<'data>>,
    pub state: PreparedPairState,
}

/// A numbered save facade. The original stand-alone constructor owns its
/// state; the application service borrows its enduring state.
pub struct NumberedSaveOwner<'w, 'a, I: SectorIo, P, S = NumberedSaveState> {
    worker: &'w mut SectorFileWorker<'a, I>,
    profile: &'w mut P,
    state: S,
}
impl<'w, 'a, I: SectorIo, P: NumberProfile> NumberedSaveOwner<'w, 'a, I, P> {
    pub fn new(worker: &'w mut SectorFileWorker<'a, I>, profile: &'w mut P, mode: FrameNumber) -> Self {
        Self { worker, profile, state: NumberedSaveState::new(mode) }
    }

    /// An independently admitted configuration request.
    pub fn apply_configuration(&mut self, mode: FrameNumber) -> Result<ModeChange, NumberingError> {
        self.apply_configuration_inner(mode)
    }

    /// Direct lower group-zero setting operation.
    pub fn apply_mode(&mut self, mode: FrameNumber) -> Result<(), NumberingError> {
        self.apply_mode_inner(mode)
    }
}
impl<I: SectorIo, P: NumberProfile, S: BorrowMut<NumberedSaveState>> NumberedSaveOwner<'_, '_, I, P, S> {

    /// Separately accepted configuration request; no delivery or admission is
    /// inferred from a menu assignment, picker completion, or settings reload.
    /// Applied means the group-zero operation ran, not backup durability.
    fn apply_configuration_inner(&mut self, mode: FrameNumber) -> Result<ModeChange, NumberingError> {
        if self.worker.has_outstanding_numbered_save() || self.state.borrow().pending.is_some() { return Err(NumberingError::OutstandingSave); }
        if mode == self.state.borrow().mode { return Ok(ModeChange::Unchanged); }
        self.apply_mode_inner(mode)?;
        Ok(ModeChange::Applied)
    }

    /// Apply FRAME NO. CONT/RENEW: the setting operation persists the current
    /// group counter or resets the service. It is separate from consulting the mode.
    fn apply_mode_inner(&mut self, mode: FrameNumber) -> Result<(), NumberingError> {
        let state = self.state.borrow_mut();
        if self.worker.has_outstanding_numbered_save() || state.pending.is_some() { return Err(NumberingError::OutstandingSave); }
        let card = inventory(self.worker.catalog())?;
        state.known = state.known.max(card.counter);
        match mode {
            FrameNumber::Continuous => self.profile.write(self.worker.catalog().current_drive(), state.known),
            FrameNumber::Renew => self.profile.reset(),
        }
        state.mode = mode;
        Ok(())
    }

    pub fn select(&mut self) -> Result<SelectedPath, NumberingError> {
        let state = self.state.borrow_mut();
        if self.worker.has_outstanding_numbered_save() || state.pending.is_some() { return Err(NumberingError::OutstandingSave); }
        let card = inventory(self.worker.catalog())?;
        state.known = state.known.max(card.counter);
        let mut last = scanned_pair(state.known, card.maximum, card.first_exists);
        let drive = self.worker.catalog().current_drive();
        if state.mode == FrameNumber::Continuous {
            let persisted = self.profile.read(drive);
            if persisted != (Pair { directory: 0, file: 0 })
                && (!(100..=999).contains(&persisted.directory) || persisted.file > 9999) {
                return Err(NumberingError::InvalidProfile);
            }
            // Every recognized folder belongs to group zero; all other DCF ownership
            // was refused while scanning, so no profile-owner substitution is guessed.
            last = merge_profile(last, persisted);
        }
        last = first_group_pair(last, card.maximum, card.maximum, card.first_exists);
        let next = allocate_pair(last, card.maximum, false, 0, || 1).map_err(NumberingError::Decision)?;
        let selected = SelectedPath::new(drive, next.pair);
        state.pending = Some(selected);
        Ok(selected)
    }

    /// The actual prepared-image develop route, through the facade and save machine.
    /// Return its session even on refusal so the outstanding state remains observable.
    pub fn save_prepared<'s, C: Services + SessionContext, R: FnMut(MediaReport)>(
        &mut self, selected: &'s SelectedPath, buffers: &'s [&'s [u8]], context: &mut C,
        report: R, kind: SaveRequest, bank: DescriptorBank, variant: StorageVariant, cached_status: RawStatus,
    ) -> Result<(SaveSession<'s, FileHandle>, Result<i32, SessionError<SectorSaveError>>), NumberingError> {
        self.check_selected(selected)?;
        if matches!(kind, SaveRequest::Other(_)) { return Err(NumberingError::UnsupportedRequest); }
        let mut report = report;
        let member = PreparedMember { buffers, context, variant, cached_status };
        let outcome = self.run_member(selected, member, &mut report, kind, bank);
        self.finish_reservation();
        Ok((outcome.session, outcome.result))
    }

    /// Explicit host Primary then Raw sequence, not a stock ordering or atomicity law.
    /// Both members use the one selected basename and exclusively borrowed worker.
    pub fn save_prepared_pair<'s, C1: Services + SessionContext, C2: Services + SessionContext, R: FnMut(MediaReport)>(
        &mut self, selected: &'s SelectedPath, primary: PreparedMember<'s, '_, C1>,
        raw: PreparedMember<'s, '_, C2>, mut report: R,
    ) -> Result<PreparedPairOutcome<'s>, NumberingError> {
        self.check_selected(selected)?;
        let validated = primary.validate().and_then(|()| raw.validate())
            .and_then(|()| preflight_group(self.worker.catalog(), selected));
        if let Err(error) = validated {
            self.finish_reservation();
            return Err(error);
        }
        let jpg = selected.member_name(b".JPG");
        let raf = selected.member_name(b".RAF");
        let primary = self.run_member(selected, primary, &mut report, SaveRequest::Primary, DescriptorBank::BANK0);
        let raw = if primary.written(&jpg) {
            Some(self.run_member(selected, raw, &mut report, SaveRequest::Raw, DescriptorBank::BANK2))
        } else { None };
        let state = if self.worker.has_outstanding_numbered_save() { PreparedPairState::Outstanding }
            else if raw.as_ref().is_some_and(|outcome| outcome.written(&raf)) { PreparedPairState::Complete }
            else { PreparedPairState::Incomplete };
        self.finish_reservation();
        Ok(PreparedPairOutcome { pair: selected.pair(), primary, raw, state })
    }

    fn check_selected(&self, selected: &SelectedPath) -> Result<(), NumberingError> {
        if self.worker.has_outstanding_numbered_save() { return Err(NumberingError::OutstandingSave); }
        if self.state.borrow().pending.as_ref() != Some(selected) { return Err(NumberingError::UnselectedPath); }
        Ok(())
    }

    fn finish_reservation(&mut self) {
        if !self.worker.has_outstanding_numbered_save() { self.state.borrow_mut().pending = None; }
    }

    fn run_member<'s, C: Services + SessionContext, R: FnMut(MediaReport)>(
        &mut self, selected: &'s SelectedPath, member: PreparedMember<'s, '_, C>,
        report: &mut R, kind: SaveRequest, bank: DescriptorBank,
    ) -> PreparedMemberOutcome<'s> {
        let state = self.state.borrow_mut();
        let mut session = SaveSession::new_numbered(selected.base(), member.buffers);
        let mut adapter = SectorSaveWorker { worker: self.worker, profile: self.profile,
            known: &mut state.known, selected, opened: None, report };
        let result = develop::save_prepared(member.context, kind, &mut session, &mut adapter, bank, member.variant, member.cached_status);
        if session.registered() || session.handle().is_some() {
            self.worker.retain_outstanding_numbered_save();
        }
        PreparedMemberOutcome { session, result }
    }
}

struct SectorSaveWorker<'w, 'a, I: SectorIo, P, R> {
    worker: &'w mut SectorFileWorker<'a, I>,
    profile: &'w mut P,
    known: &'w mut Pair,
    selected: &'w SelectedPath,
    opened: Option<(FileHandle, Pair)>,
    report: R,
}
impl<I: SectorIo, P, R: FnMut(MediaReport)> SectorSaveWorker<'_, '_, I, P, R> {
    fn deliver<T>(&mut self, reply: WorkerReply<T>) -> Result<FileReply<T>, SectorSaveError> {
        let translation = reply.status.map_err(SectorSaveError::Catalog)?;
        if let Some(report) = translation.report { (self.report)(report); }
        Ok(FileReply { status: translation.status.0, value: reply.value })
    }
}

impl<I: SectorIo, P: NumberProfile, R> WrittenPairPort for SectorSaveWorker<'_, '_, I, P, R> {
    fn known_directory(&mut self) -> u16 { self.known.directory }
    fn known_file(&mut self) -> u16 { self.known.file }
    fn advance(&mut self, pair: Pair) { *self.known = pair; }
    fn publish_profile(&mut self, pair: Pair) {
        self.profile.write(self.worker.catalog().current_drive(), pair);
    }
}
impl<I: SectorIo, P: NumberProfile, R: FnMut(MediaReport)> SaveWorker for SectorSaveWorker<'_, '_, I, P, R> {
    type Handle = FileHandle;
    type Error = SectorSaveError;

    fn open(&mut self, path: &str, mode: OpenMode) -> Result<FileReply<Option<FileHandle>>, Self::Error> {
        assert_eq!(mode, OpenMode::Create);
        let path = MediaPath::parse(path).map_err(SectorSaveError::Catalog)?;
        let reply = self.worker.create_exclusive(&path);
        let reply = self.deliver(reply)?;
        self.opened = reply.value.map(|handle| (handle, self.selected.pair));
        Ok(reply)
    }
    fn seek_end(&mut self, handle: FileHandle) -> Result<FileReply<u32>, Self::Error> {
        let reply = self.worker.seek_end(handle);
        self.deliver(reply)
    }
    fn write(&mut self, handle: FileHandle, data: &[u8]) -> Result<FileReply<u32>, Self::Error> {
        let reply = self.worker.write(handle, data);
        self.deliver(reply)
    }
    fn close(&mut self, handle: FileHandle) -> Result<FileReply<u32>, Self::Error> {
        let (opened, pair) = self.opened.take().unwrap();
        assert_eq!(opened, handle);
        let reply = self.worker.close(handle);
        let reply = self.deliver(reply)?;
        // note_written precedes completion and is independent of FRAME NO. mode.
        // A later interrupted-success deletion does not roll back the counter.
        if reply.status == 0 { advance_written_pair(self, pair); }
        Ok(reply)
    }
    fn delete(&mut self, path: &str) -> Result<FileReply<u32>, Self::Error> {
        let reply = self.worker.delete(path);
        self.deliver(reply)
    }
    fn release(&mut self, _: Option<FileHandle>) -> Result<FileReply<u32>, Self::Error> {
        // The retained release contract is distinct from close and delete.
        Err(SectorSaveError::ReleaseUnavailable)
    }
}
