use core::borrow::BorrowMut;
use xm1_develop_save::{SaveRequest, Services as DevelopServices};
use xm1_develop_save::still_output::{FinalizedJpeg, OutputExtent};
use xm1_save_file_machine::machine::WorkerCompletion;
use xm1_save_portable::{contract::*, ports::*, session::SessionContext};
use xm1_sector_save::{NumberPair, NumberProfile, NumberedSaveOwner, NumberedSaveState};
use xm1_vendor_protocol::{filesystem_catalog::Drive, filesystem_format::{FormatError, Sector}, filesystem_runtime::{HostVolume, SectorIo}};

/// Deterministic host refusal after the first actual data sector of the
/// independently encoded input. No modification to the file service itself.
pub(crate) struct FailingVolume<'a> {
    pub(crate) medium: HostVolume<'a>,
    pub(crate) first_data: &'a [u8],
    pub(crate) fail_write: Option<&'a [u8]>,
    pub(crate) seen_first: bool,
    pub(crate) fail_flush: bool,
    pub(crate) refused: bool,
}
impl SectorIo for FailingVolume<'_> {
    fn sector_bytes(&self) -> u16 { self.medium.sector_bytes() }
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> { self.medium.read(sector, output) }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        if self.seen_first && self.fail_write == Some(bytes) {
            self.refused = true;
            return Err(FormatError::Write);
        }
        if bytes == self.first_data { self.seen_first = true; }
        self.medium.write(sector, bytes)
    }
    fn flush(&mut self) -> Result<(), FormatError> {
        if self.fail_flush && self.seen_first { self.refused = true; return Err(FormatError::Flush); }
        self.medium.flush()
    }
}

#[derive(Default)]
pub(crate) struct PreparedFrame {
    pub interrupted: bool,
    pub admission_attempts: usize,
    raw: bool,
    admitted: bool,
    bypass: bool,
    started: bool,
    initialized: bool,
    pub advanced: bool,
    traced: bool,
    metadata: Option<MetadataPass>,
    mode: Option<SaveMode>,
    stages: Vec<StagePoint>,
    pub one: Option<TaskId>,
    pub two: Option<TaskId>,
    pub completed: Option<bool>,
}
impl PreparedFrame {
    pub fn new(interrupted: bool) -> Self { Self { interrupted, admitted: true, ..Default::default() } }
    pub fn primary_bypass() -> Self { Self { admitted: true, bypass: true, ..Default::default() } }
    pub fn raw(admitted: bool, bypass: bool) -> Self { Self { raw: true, admitted, bypass, ..Default::default() } }
    fn bank(&self) -> DescriptorBank { if self.raw { DescriptorBank::BANK2 } else { DescriptorBank::BANK0 } }
}
impl DevelopServices for PreparedFrame {
    fn admitted(&mut self, kind: SaveRequest) -> bool {
        self.admission_attempts += 1;
        self.admitted && kind == if self.raw { SaveRequest::Raw } else { SaveRequest::Primary }
    }
    fn advance(&mut self) { self.advanced = true; }
    fn initialize_status(&mut self) { self.initialized = true; }
    fn begin(&mut self) -> i32 { assert!(self.initialized); self.started = true; 0 }
    fn bypass_storage(&mut self) -> bool { self.bypass }
    fn storage_ready(&mut self) -> bool { true }
    fn trace_end(&mut self, _: SaveRequest) { self.traced = true; }
    fn complete(&mut self, completed: bool) -> i32 {
        assert!(self.one.is_none() && self.two.is_none());
        self.completed = Some(completed);
        0
    }
}
impl FrameAccess for PreparedFrame {
    fn frame_state(&mut self) -> FrameState { FrameState::ONE }
    fn subframe_command(&mut self) -> SubframeCommand { SubframeCommand::ZERO }
    fn extent_preset(&mut self) -> ExtentPreset { ExtentPreset::Zero }
    fn extent_layout(&mut self) -> ExtentLayout { ExtentLayout::from_word(0) }
    fn write_save_mode(&mut self, bank: DescriptorBank, mode: SaveMode) {
        assert_eq!(bank, self.bank());
        self.mode = Some(mode);
    }
    fn clear_descriptor_word(&mut self, bank: DescriptorBank) { assert_eq!(bank, self.bank()); }
}
impl SelectorService for PreparedFrame {
    fn present(&mut self) -> bool { false }
    fn save_dispatch(&mut self) -> SaveDispatch { unreachable!() }
    fn profile(&mut self) -> ServiceProfile { unreachable!() }
}
impl MetadataService for PreparedFrame {
    fn prepare_metadata(&mut self, pass: MetadataPass) {
        assert!(self.started);
        assert!(self.metadata.replace(pass).is_none());
    }
}
impl ExtentService for PreparedFrame {
    fn set_extent_preset(&mut self, preset: ExtentPreset) { assert_eq!(preset, ExtentPreset::Zero); }
    fn name_extent(&mut self, _: DescriptorBank) { unreachable!() }
    fn copy_extent_name(&mut self, _: DescriptorBank) { unreachable!() }
}
impl SessionContext for PreparedFrame {
    fn sample_cached_state(&mut self) {
        assert_eq!(self.metadata, Some(if self.raw { MetadataPass::Alternate } else { MetadataPass::Selected }));
        assert_eq!(self.mode, Some(if self.raw { SaveMode::Three } else { SaveMode::Zero }));
    }
    fn stage(&mut self, point: StagePoint) { self.stages.push(point); }
    fn current_task(&mut self) -> Option<TaskId> { TaskId::from_word(17) }
    fn set_save_task(&mut self, slot: SaveTaskSlot, task: Option<TaskId>) {
        let previous = match slot { SaveTaskSlot::PhaseOne => &mut self.one, SaveTaskSlot::PhaseTwo => &mut self.two };
        assert_ne!(previous.is_some(), task.is_some());
        *previous = task;
    }
    fn interrupted(&mut self) -> bool { self.interrupted }
}

pub(crate) struct Profile {
    pub pair: NumberPair,
    pub writes: Vec<NumberPair>,
    pub reads: usize,
    pub resets: usize,
}
impl Profile {
    pub fn new(pair: NumberPair) -> Self { Self { pair, writes: Vec::new(), reads: 0, resets: 0 } }
}
impl NumberProfile for Profile {
    fn read(&mut self, drive: Drive) -> NumberPair {
        assert_eq!(drive.byte(), b'A');
        self.reads += 1;
        self.pair
    }
    fn write(&mut self, drive: Drive, pair: NumberPair) {
        assert_eq!(drive.byte(), b'A');
        self.writes.push(pair);
        self.pair = pair;
    }
    fn reset(&mut self) {
        self.resets += 1;
        self.pair = NumberPair { directory: 0, file: 0 };
    }
}

pub(crate) struct SavedSelection {
    pair: NumberPair,
    path: String,
}
impl SavedSelection {
    pub fn pair(&self) -> NumberPair { self.pair }
    pub fn as_str(&self) -> &str { &self.path }
    pub fn from_capture(observation: &xm1_sector_save::capture_save::CaptureSaveObservation) -> Self {
        Self { pair: observation.selected.pair(), path: observation.saved_path.as_ref().unwrap().as_str().to_owned() }
    }
}

pub(crate) fn save_one<I: SectorIo, P: NumberProfile, S: BorrowMut<NumberedSaveState>>(owner: &mut NumberedSaveOwner<'_, '_, I, P, S>, bytes: &[u8], interrupted: bool) -> SavedSelection {
    let selected = owner.select().unwrap();
    let buffers: Vec<_> = bytes.chunks(1536).collect();
    let mut context = PreparedFrame::new(interrupted);
    let (session, result) = owner.save_prepared(&selected, &buffers, &mut context,
        |report| panic!("unexpected media report: {report:?}"),
        SaveRequest::Primary, DescriptorBank::BANK0, StorageVariant::Direct, RawStatus(2)).unwrap();
    assert_eq!(result, Ok(0));
    assert_eq!(session.result(), Some(0));
    assert!(session.handle().is_none() && !session.registered());
    let path = session.resolved_path().unwrap();
    assert_eq!(path, format!("{}.JPG", selected.base()));
    assert_eq!(session.saved_path(), (!interrupted).then_some(path));
    assert_eq!(context.completed, Some(!interrupted));
    assert_eq!(context.stages, [StagePoint::Start, StagePoint::End]);
    assert!(context.traced && !context.advanced);
    assert!(context.one.is_none() && context.two.is_none());
    assert_eq!(session.cancel_finished(), interrupted);
    if !interrupted {
        assert!(matches!(session.last_completion(), Some(WorkerCompletion::Closed(reply)) if reply.status == 0));
    }
    println!("selected {path}");
    SavedSelection { pair: selected.pair(), path: path.to_owned() }
}

pub(crate) struct Guarded<'a> { source: &'a [u8], backing: [Vec<u8>; 3], lengths: [usize; 3] }
impl<'a> Guarded<'a> {
    pub fn new(source: &'a [u8]) -> Self {
        let (header, rest) = source.split_at(1536);
        let (scan, final_part) = rest.split_at(rest.len() - 31);
        let pieces = [header, scan, final_part];
        let backing = pieces.map(|piece| {
            let mut storage = vec![0xa5; 7];
            storage.extend_from_slice(piece);
            storage.extend_from_slice(&[0x5a; 13]);
            storage
        });
        Self { source, backing, lengths: pieces.map(<[u8]>::len) }
    }
    pub fn extent(&self, part: usize) -> OutputExtent<'_> {
        OutputExtent { storage: Some(&self.backing[part][7..]), bytes: self.lengths[part] as u32 }
    }
    pub fn descriptor(&self) -> FinalizedJpeg<'_> {
        FinalizedJpeg::checked(self.extent(0), self.extent(1), self.extent(2)).unwrap()
    }
    pub fn verify_returned(&self, descriptor: FinalizedJpeg<'_>) {
        assert_eq!(descriptor.byte_len() as usize, self.source.len());
        let mut offset = 0;
        for (part, bytes) in descriptor.buffers().iter().enumerate() {
            assert_eq!(bytes.as_ptr(), self.backing[part][7..].as_ptr());
            assert_eq!(bytes.len(), self.lengths[part]);
            assert_eq!(*bytes, &self.source[offset..offset + bytes.len()]);
            offset += bytes.len();
        }
        assert_eq!(offset, self.source.len());
        for storage in &self.backing {
            assert_eq!(&storage[..7], &[0xa5; 7]);
            assert_eq!(&storage[storage.len()-13..], &[0x5a; 13]);
        }
    }
}
