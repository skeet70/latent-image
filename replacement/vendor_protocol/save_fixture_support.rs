use xm1_develop_save::{SaveRequest, Services as DevelopServices};
use xm1_save_file_machine::machine::WorkerCompletion;
use xm1_save_portable::{contract::*, ports::*, session::SessionContext};
use xm1_sector_save::{NumberPair, NumberProfile, NumberedSaveOwner};
use xm1_vendor_protocol::{filesystem_catalog::Drive, filesystem_runtime::SectorIo};

#[derive(Default)]
pub(crate) struct PreparedFrame {
    pub interrupted: bool,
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
    pub fn raw(admitted: bool, bypass: bool) -> Self { Self { raw: true, admitted, bypass, ..Default::default() } }
    fn bank(&self) -> DescriptorBank { if self.raw { DescriptorBank::BANK2 } else { DescriptorBank::BANK0 } }
}
impl DevelopServices for PreparedFrame {
    fn admitted(&mut self, kind: SaveRequest) -> bool {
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
}

pub(crate) fn save_one<I: SectorIo, P: NumberProfile>(owner: &mut NumberedSaveOwner<'_, '_, I, P>, bytes: &[u8], interrupted: bool) -> SavedSelection {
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
