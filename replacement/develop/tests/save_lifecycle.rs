//! Synthetic service fixture: starts with an admitted develop frame, not a shutter event.
//! Payload bytes, media context and service completions are independent test inputs.
#![allow(dead_code)]

#[path = "../src/save_stage.rs"]
mod save_stage;
#[path = "../../save/src/contract.rs"]
mod contract;
#[path = "../../save/src/facade.rs"]
mod facade;
#[path = "../../save/src/ports.rs"]
mod ports;
#[path = "../../save_file_machine/src/machine.rs"]
mod machine;
#[path = "../../dcf_numbering/src/numbering.rs"]
mod numbering;
#[path = "../src/ordinary_scatter.rs"]
mod ordinary_scatter;

#[test]
fn ordinary_scatter_keeps_presence_and_extent_distinct_until_final_slot() {
    use ordinary_scatter::{ordinary_scatter, Entry, Part};
    let mut emitted = Vec::new();
    let final_slot = ordinary_scatter(true, |part| {
        let (data, bytes) = match part {
            Part::Header => (0, 31),
            Part::Scan => (20, 0),
            Part::Secondary => (30, 12),
            Part::Final => (40, 0),
        };
        Entry { data, present: data != 0, bytes }
    }, |slot, entry| emitted.push((slot, entry.data, entry.bytes)));
    assert_eq!(emitted, [(1, 0, 31), (1, 20, 0), (1, 30, 12), (2, 40, 0)]);
    assert_eq!(final_slot, 2);
    emitted.clear();
    let final_slot = ordinary_scatter(false, |part| {
        let (data, bytes) = match part {
            Part::Header => (10, 31),
            Part::Scan => (20, 12),
            Part::Secondary => panic!("unselected secondary scatter lane"),
            Part::Final => (0, 17),
        };
        Entry { data, present: data != 0, bytes }
    }, |slot, entry| emitted.push((slot, entry.data, entry.bytes)));
    assert_eq!(emitted, [(1, 10, 31), (2, 20, 12), (3, 0, 17)]);
    assert_eq!(final_slot, 3);
}

use contract::*;
use machine::{Extension, Fault, Guest, Message, OpenMode, Request, State, Task, Worker, RECORD, SAVED_PATH};
use ports::*;
use save_stage::{SaveRequest, StorageResult};
use std::cell::Cell;
use std::collections::{BTreeMap, VecDeque};

const DESCRIPTOR: u32 = 0x400000;
const MESSAGE: u32 = 0x500000;
const DATA: u32 = 0x600000;
const CONTEXT: u32 = 0x1000000;
const DCIM: u32 = 0x2000000;
const SLOT: u32 = 32;
const TASK: Task = Task(RECORD);
const HANDLE: u32 = 1;
const SAVE_CALLBACK: u32 = 2;
const RELEASE_CALLBACK: u32 = 3;

thread_local! {
    static COMPLETION: Cell<Option<i32>> = const { Cell::new(None) };
    static RELEASED: Cell<bool> = const { Cell::new(false) };
}

extern "C" fn saved(code: i32) { COMPLETION.set(Some(code)); }
extern "C" fn released() { RELEASED.set(true); }

#[derive(Default)]
struct Card {
    memory: BTreeMap<u32, u8>,
    files: BTreeMap<String, Vec<u8>>,
    open: Option<(String, Vec<u8>)>,
    registered: bool,
    messages: VecDeque<(Message, u32, u32)>,
    completion: Option<SaveCompletion>,
    release: Option<ReleaseCompletion>,
    profile: (u32, u32),
    snapshots: usize,
    faults: Vec<Fault>,
    close_status: u32,
}

impl Card {
    fn new() -> Self {
        let mut card = Self { profile: (106, 6058), ..Self::default() };
        card.put(DCIM, b"\\DCIM\\");
        card.put(CONTEXT, b"DSCF");
        card.put(CONTEXT + 0x21da, b"_FUJI");
        card.w32(CONTEXT + 0x2210, 1);
        card.w8(CONTEXT + 0x2600, 1);
        card.w32(CONTEXT + 0x2168, 106);
        card.w32(CONTEXT + 0x216c, 6058);
        card.w32(CONTEXT + 0x21b8, 106);
        card.w32(CONTEXT + 0x21d4, 106 | (6058 << 16));
        card.w32(CONTEXT + 0x16c6c, 1);
        card
    }

    fn put(&mut self, address: u32, bytes: &[u8]) {
        for (index, &byte) in bytes.iter().enumerate() { self.w8(address + index as u32, byte); }
    }
    fn bytes(&self, address: u32, length: u32) -> Vec<u8> {
        (0..length).map(|i| self.r8(address + i)).collect()
    }
    fn text(&self, address: u32) -> String {
        let length = (0..48).find(|i| self.r8(address + i) == 0).expect("terminated path");
        String::from_utf8(self.bytes(address, length)).unwrap()
    }
    fn state(&self) -> u32 { self.r32(RECORD + 0xc) }
    fn pump(&mut self) {
        while let Some((message, status, value)) = self.messages.pop_front() {
            assert!(self.registered);
            self.w32(RECORD + 0x18, MESSAGE);
            self.w32(MESSAGE + 4, status);
            self.w32(MESSAGE + 8, value);
            match (self.state(), message) {
                (0, Message::Start) => machine::open(self, TASK),
                (1, Message::Opened) => machine::opened(self, TASK),
                (1, Message::Written) => machine::written(self, TASK),
                (2, Message::Closed) => machine::closed(self, TASK),
                (0, Message::Cancel) => machine::cancel_idle(self, TASK),
                (0, Message::Deleted) => machine::deleted_idle(self, TASK),
                _ => panic!("unexpected state/message: {:?}", (self.state(), message)),
            }
        }
    }
    // The file-service close supplies the catalog slot for DCF note_written.
    fn note_file(&mut self, path: &str) {
        let directory: u16 = path[8..11].parse().unwrap();
        let file: u16 = path[21..25].parse().unwrap();
        self.w32(CONTEXT + 16 * SLOT + 4, u32::from(directory) | (u32::from(file) << 16));
        numbering::note_written(self, SLOT, numbering::FolderScratch {
            request: 0x700000, entry: 0x700040, mask: 0x700100,
        });
    }
}

impl Guest for Card {
    fn r8(&self, address: u32) -> u8 { self.memory.get(&address).copied().unwrap_or(0) }
    fn r32(&self, address: u32) -> u32 { u32::from_le_bytes([0, 1, 2, 3].map(|i| self.r8(address + i))) }
    fn w8(&mut self, address: u32, value: u8) { self.memory.insert(address, value); }
    fn w32(&mut self, address: u32, value: u32) { self.put(address, &value.to_le_bytes()); }
    fn register(&mut self, record: u32, _: Worker) {
        assert_eq!(record, RECORD);
        assert!(!self.registered);
        assert_eq!(self.state(), State::Idle as u32);
        self.registered = true;
        self.w32(RECORD + 0x1c, RECORD);
    }
    fn unregister(&mut self, record: u32) {
        assert_eq!(record, RECORD);
        assert!(self.registered);
        assert_eq!(self.state(), State::Idle as u32);
        self.registered = false;
    }
    fn post(&mut self, record: u32, message: Message, status: u32, value: u32) {
        assert_eq!(record, RECORD);
        self.messages.push_back((message, status, value));
    }
    fn request(&mut self, request: Request) -> u32 {
        match request {
            Request::Open { name, mode: OpenMode::Create } => {
                let path = self.text(name);
                assert!(!self.files.contains_key(&path), "save must not overwrite earlier files");
                assert!(self.open.replace((path, Vec::new())).is_none());
                machine::on_opened(self, 0, HANDLE);
            }
            Request::Write { handle: HANDLE, size, data } => {
                let bytes = self.bytes(data, size);
                self.open.as_mut().unwrap().1.extend(bytes);
                assert!(!self.files.contains_key(&self.open.as_ref().unwrap().0));
                machine::on_written(self, 0, size);
            }
            Request::Close { handle: HANDLE } => {
                let (path, bytes) = self.open.take().unwrap();
                if self.close_status == 0 {
                    self.note_file(&path);
                    assert!(self.files.insert(path, bytes).is_none());
                }
                let status = self.close_status;
                machine::on_closed(self, status);
            }
            Request::Delete { path } => {
                let path = self.text(path);
                assert!(self.files.remove(&path).is_some());
                machine::on_deleted(self, 0);
            }
            _ => panic!("unexpected ordinary-save request: {request:?}"),
        }
        HANDLE
    }
    fn report(&mut self, fault: Fault) { self.faults.push(fault); }
    fn prepare_name(&mut self, name: u32, prefix: Option<[u8; 5]>) {
        assert!(prefix.is_none());
        assert_eq!(numbering::prepare_name(self, name, 0, 0), numbering::Status::Done);
    }
    fn set_prefix_mode(&mut self, mode: u32) { numbering::set_prefix_mode(self, mode); }
    fn property(&mut self, _: u32) -> u8 { panic!("unexpected property read") }
    fn copy_string(&mut self, destination: u32, source: u32) {
        let text = self.text(source);
        self.put(destination, text.as_bytes());
        self.w8(destination + text.len() as u32, 0);
    }
    fn append_extension(&mut self, name: u32, extension: Extension) {
        let end = name + self.text(name).len() as u32;
        self.put(end, &machine::EXTENSIONS[extension as usize][..5]);
    }
    fn copy_memory(&mut self, destination: u32, source: u32, length: u32) {
        let bytes = self.bytes(source, length);
        self.put(destination, &bytes);
    }
    fn complete(&mut self, completion: u32, result: i32) {
        assert_eq!(completion, SAVE_CALLBACK);
        assert!(!self.registered);
        assert!(self.open.is_none());
        if result == 0 { assert!(self.files.contains_key(&self.text(SAVED_PATH))); }
        unsafe { (self.completion.take().unwrap().0)(result) };
    }
    fn run(&mut self, pending: u32) {
        assert_eq!(pending, RELEASE_CALLBACK);
        assert!(!self.registered);
        unsafe { (self.release.take().unwrap().0)() };
    }
}

impl numbering::Guest for Card {
    fn read_u8(&self, address: u32) -> u8 { self.r8(address) }
    fn read_u16(&self, address: u32) -> u16 { u16::from_le_bytes([self.r8(address), self.r8(address + 1)]) }
    fn read_u32(&self, address: u32) -> u32 { self.r32(address) }
    fn write_u8(&mut self, address: u32, value: u8) { self.w8(address, value); }
    fn write_u16(&mut self, address: u32, value: u16) { self.put(address, &value.to_le_bytes()); }
    fn write_u32(&mut self, address: u32, value: u32) { self.w32(address, value); }
    fn context(&self) -> u32 { CONTEXT }
    fn dcim_text(&self) -> u32 { DCIM }
    fn media_status(&mut self) -> u32 { 0 }
    fn current_drive(&mut self) -> u32 { b'L' as u32 }
    fn group_index(&mut self, mask: u32) -> u32 { if mask == 0 { 0xff } else { mask.trailing_zeros() } }
    fn report_folder_limit(&mut self) { panic!("unexpected folder limit") }
    fn drive_prefix(&mut self, address: u32) { self.put(address, b"L:\0"); }
    fn copy_bytes(&mut self, destination: u32, source: u32, length: u32) { self.copy_memory(destination, source, length); }
    fn format_decimal(&mut self, destination: u32, value: u32, digits: u32) {
        let text = format!("{:0width$}", value, width = digits as usize);
        assert_eq!(text.len(), digits as usize);
        self.put(destination, text.as_bytes());
    }
    fn configuration_byte(&mut self, _: u32) -> u32 { panic!("unexpected prefix configuration") }
    fn profile_directory(&mut self, _: u32, _: u32) -> u32 { self.profile.0 }
    fn profile_file(&mut self, _: u32, _: u32) -> u32 { self.profile.1 }
    fn store_profile_directory(&mut self, _: u32, group: u32, directory: u32, _: u32) { assert_eq!(group, 0); self.profile.0 = directory; }
    fn store_profile_file(&mut self, _: u32, group: u32, file: u32) { assert_eq!(group, 0); self.profile.1 = file; }
    fn reset_profile(&mut self) { panic!("unexpected reset") }
    fn refresh_snapshot(&mut self) { self.snapshots += 1; }
    fn clear_path_tail(&mut self, _: u32) { panic!("unexpected folder creation") }
    fn format_folder_number(&mut self, _: u32, _: u32) { panic!("unexpected folder creation") }
    fn copy_folder_suffix(&mut self, _: u32, _: u32) { panic!("unexpected folder creation") }
    fn open_directory(&mut self, _: u32, _: u32) -> u32 { panic!("unexpected folder creation") }
    fn entry_cluster(&mut self, _: u32) -> u32 { panic!("unexpected folder creation") }
    fn path_groups(&mut self, _: u32, _: u32) { panic!("unexpected folder creation") }
    fn translate_status(&mut self, _: u32) -> u32 { panic!("unexpected folder creation") }
}

#[derive(Debug, PartialEq, Eq)]
enum Effect { Begin, Metadata(MetadataPass), Stage(StagePoint), TraceEnd, Advance, Complete(bool) }

struct Develop {
    card: Card,
    payload: [u8; 5],
    admitted: bool,
    begin_status: i32,
    interrupted: bool,
    status: RawStatus,
    output_status: i32,
    task_one: Option<TaskId>,
    task_two: Option<TaskId>,
    effects: Vec<Effect>,
}

impl Develop {
    fn new() -> Self {
        COMPLETION.set(None);
        RELEASED.set(false);
        Self { card: Card::new(), payload: [1, 2, 3, 4, 5], admitted: true, begin_status: 0,
            interrupted: false, status: RawStatus(2), output_status: -1, task_one: None, task_two: None, effects: Vec::new() }
    }
    fn run(&mut self) -> i32 { save_stage::run(self, SaveRequest::Primary, Self::save).unwrap() }
    fn save(&mut self, kind: SaveRequest) -> Result<StorageResult, core::convert::Infallible> {
        let outcome = facade::run(self, SaveKind::from_abi(kind.word() as i32), None)?;
        Ok(StorageResult { completed: outcome.returned == SaveReturn::Success, status: outcome.status.0 })
    }
}

impl save_stage::Services for Develop {
    fn admitted(&mut self, _: SaveRequest) -> bool { self.admitted }
    fn advance(&mut self) { self.effects.push(Effect::Advance); }
    fn initialize_status(&mut self) { self.output_status = 1; }
    fn begin(&mut self) -> i32 { self.effects.push(Effect::Begin); self.begin_status }
    fn bypass_storage(&mut self) -> bool { false }
    fn storage_ready(&mut self) -> bool { true }
    fn trace_end(&mut self, _: SaveRequest) { self.effects.push(Effect::TraceEnd); }
    fn complete(&mut self, completed: bool) -> i32 {
        assert_eq!(self.card.state(), State::Idle as u32);
        assert!(!self.card.registered);
        assert!(self.card.messages.is_empty());
        assert!(self.task_one.is_none() && self.task_two.is_none());
        self.effects.push(Effect::Complete(completed));
        0
    }
}

impl FrameAccess for Develop {
    fn frame_state(&mut self) -> FrameState { FrameState::ONE }
    fn subframe_command(&mut self) -> SubframeCommand { SubframeCommand::ZERO }
    fn extent_preset(&mut self) -> ExtentPreset { ExtentPreset::Zero }
    fn extent_layout(&mut self) -> ExtentLayout { ExtentLayout::from_word(0) }
    fn write_save_mode(&mut self, bank: DescriptorBank, mode: SaveMode) {
        assert_eq!(bank, DescriptorBank::BANK0);
        self.card.w32(DESCRIPTOR + 4, mode.word());
    }
    fn clear_descriptor_word(&mut self, bank: DescriptorBank) {
        assert_eq!(bank, DescriptorBank::BANK0);
        self.card.w32(DESCRIPTOR + 0x148, 0);
    }
}
impl SelectorService for Develop {
    fn present(&mut self) -> bool { false }
    fn save_dispatch(&mut self) -> SaveDispatch { panic!("absent selector") }
    fn profile(&mut self) -> ServiceProfile { panic!("absent selector") }
}
impl MetadataService for Develop {
    fn prepare_metadata(&mut self, pass: MetadataPass) {
        self.effects.push(Effect::Metadata(pass));
        // The retained frame preparer supplies opaque encoded buffers; no focus-tag law is assumed.
        self.card.put(DATA, &self.payload);
        self.card.w32(DESCRIPTOR + 8, 0);
        self.card.w32(DESCRIPTOR + 12, 0);
        self.card.w32(DESCRIPTOR + 16, 0);
        self.card.w32(DESCRIPTOR + 20, 0);
        assert_eq!(machine::append_buffer(&mut self.card, DESCRIPTOR, DATA, 2), 0);
        assert_eq!(machine::append_buffer(&mut self.card, DESCRIPTOR, DATA + 2, 3), 0);
    }
}
impl ExtentService for Develop {
    fn set_extent_preset(&mut self, preset: ExtentPreset) { assert_eq!(machine::set_output_mode(&mut self.card, preset.word()), 1); }
    fn name_extent(&mut self, _: DescriptorBank) { panic!("unexpected extent name") }
    fn copy_extent_name(&mut self, _: DescriptorBank) { panic!("unexpected extent copy") }
}
impl StorageService for Develop {
    type Error = core::convert::Infallible;
    type SaveSignal = SaveCompletion;
    type ReleaseSignal = ReleaseCompletion;
    fn sample_cached_state(&mut self) { assert!(self.card.open.is_none()); }
    fn start(&mut self, variant: StorageVariant, bank: DescriptorBank, completion: SaveCompletion) -> Result<(), Self::Error> {
        assert_eq!(variant, StorageVariant::Direct);
        assert_eq!(bank, DescriptorBank::BANK0);
        assert!(self.task_one.is_some());
        assert!(self.card.completion.replace(completion).is_none());
        machine::begin(&mut self.card, Worker(1), DESCRIPTOR, SAVE_CALLBACK, false);
        assert!(self.card.open.is_none());
        Ok(())
    }
    fn register_release(&mut self, completion: ReleaseCompletion) -> Result<(), Self::Error> {
        assert!(self.task_two.is_some());
        assert!(self.card.release.replace(completion).is_none());
        machine::request_cancel(&mut self.card, RELEASE_CALLBACK);
        Ok(())
    }
}
impl TaskService for Develop {
    fn stage(&mut self, point: StagePoint) { self.effects.push(Effect::Stage(point)); }
    fn current_task(&mut self) -> Option<TaskId> { TaskId::from_word(17) }
    fn wait(&mut self, mask: WaitMask, _: WaitTimeout) -> Result<SaveFlags, Self::Error> {
        self.card.pump();
        if mask == WaitMask::PHASE_ONE {
            assert!(self.task_one.is_some());
            let code = COMPLETION.take().expect("save must signal completion after closing");
            self.status = RawStatus::from_completion(CompletionCode(code));
            Ok(SaveFlags::from_word(SignalMask::COMPLETION.word() | if self.interrupted { SaveFlags::INTERRUPTION } else { 0 }))
        } else {
            assert_eq!(mask, WaitMask::PHASE_TWO);
            assert!(self.task_two.is_some());
            assert!(RELEASED.replace(false), "release must signal before the second wait returns");
            Ok(SaveFlags::from_word(SignalMask::COMPLETION.word()))
        }
    }
    fn set_save_task(&mut self, slot: SaveTaskSlot, task: Option<TaskId>) {
        let current = match slot { SaveTaskSlot::PhaseOne => &mut self.task_one, SaveTaskSlot::PhaseTwo => &mut self.task_two };
        assert_ne!(current.is_some(), task.is_some());
        *current = task;
    }
}
impl CompletionState for Develop {
    fn save_status(&mut self) -> RawStatus { self.status }
    fn save_completion(&self) -> SaveCompletion { SaveCompletion(saved) }
    fn release_completion(&self) -> ReleaseCompletion { ReleaseCompletion(released) }
}

#[test]
fn four_admitted_frames_close_as_distinct_consecutive_files_before_develop_completion() {
    let mut develop = Develop::new();
    for index in 0..4u8 {
        develop.payload[0] = index;
        develop.effects.clear();
        assert_eq!(develop.run(), 0);
        assert_eq!(develop.effects, [Effect::Begin, Effect::Metadata(MetadataPass::Selected),
            Effect::Stage(StagePoint::Start), Effect::Stage(StagePoint::End), Effect::TraceEnd, Effect::Complete(true)]);
        let path = format!("L:\\DCIM\\106_FUJI\\DSCF{:04}.JPG", 6059 + u32::from(index));
        assert_eq!(develop.card.text(SAVED_PATH), path);
        assert_eq!(develop.card.files[&path], develop.payload);
        assert_eq!(develop.card.files.len(), usize::from(index) + 1);
        assert_eq!(develop.card.profile, (106, 6059 + u32::from(index)));
    }
    assert_eq!(develop.card.snapshots, 4);
    assert!(develop.card.faults.is_empty());
    assert_eq!(develop.card.files["L:\\DCIM\\106_FUJI\\DSCF6059.JPG"], [0, 2, 3, 4, 5]);
}

#[test]
fn a_refused_or_interrupted_develop_begin_does_not_start_storage() {
    let mut develop = Develop::new();
    develop.admitted = false;
    assert_eq!(develop.run(), 0);
    assert_eq!(develop.effects, [Effect::Advance]);
    assert_eq!(develop.output_status, -1);
    develop.effects.clear();
    develop.admitted = true;
    develop.begin_status = 5;
    assert_eq!(develop.run(), 5);
    assert_eq!(develop.effects, [Effect::Begin]);
    assert!(develop.card.files.is_empty());
    assert!(!develop.card.registered);
    assert!(develop.card.messages.is_empty());
    assert_eq!(develop.card.profile, (106, 6058));
}

#[test]
fn interruption_after_save_runs_release_before_develop_completes_and_allows_another_save() {
    let mut develop = Develop::new();
    assert_eq!(develop.run(), 0);
    develop.effects.clear();
    develop.interrupted = true;
    assert_eq!(develop.run(), 0);
    assert_eq!(develop.effects.last(), Some(&Effect::Complete(false)));
    assert_eq!(develop.card.files.keys().cloned().collect::<Vec<_>>(), ["L:\\DCIM\\106_FUJI\\DSCF6059.JPG"]);
    assert_eq!(develop.card.r8(SAVED_PATH), 0);
    assert_eq!(develop.card.r32(machine::PENDING), 0);
    develop.interrupted = false;
    develop.effects.clear();
    assert_eq!(develop.run(), 0);
    assert_eq!(develop.effects.last(), Some(&Effect::Complete(true)));
    assert_eq!(develop.card.files.len(), 2);
}

#[test]
fn a_failed_close_never_completes_develop_as_a_success() {
    let mut develop = Develop::new();
    develop.card.close_status = 1;
    assert_eq!(develop.run(), 2);
    assert_eq!(develop.effects.last(), Some(&Effect::Advance));
    assert!(!develop.effects.contains(&Effect::Complete(true)));
    assert_eq!(develop.card.faults, [Fault::Close]);
    assert!(develop.card.files.is_empty());
    assert!(!develop.card.registered);
    assert!(develop.task_one.is_none());
    assert_eq!(develop.card.profile, (106, 6058));
    develop.card.close_status = 0;
    assert_eq!(develop.run(), 0);
    assert_eq!(develop.card.files.len(), 1);
}
