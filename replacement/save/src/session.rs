//! Adapter from the existing save facade to the owned, typed save machine.
//! A worker refusal is not a file completion. The session remains owned by the caller.

use super::{contract::*, ports::*};
use xm1_save_file_machine::machine::{SaveSession, SaveSessionError, SaveWorker};

/// Frame preparation and application task bookkeeping stay with their owners.
/// The portable session delivers its own storage completions without a global callback.
pub trait SessionContext: FrameAccess + SelectorService + MetadataService + ExtentService {
    fn sample_cached_state(&mut self);
    fn stage(&mut self, point: StagePoint);
    fn current_task(&mut self) -> Option<TaskId>;
    fn set_save_task(&mut self, slot: SaveTaskSlot, task: Option<TaskId>);
    fn interrupted(&mut self) -> bool;
}

#[derive(Debug, PartialEq, Eq)]
pub enum SessionError<E> {
    Machine(SaveSessionError<E>),
    WrongDescriptor,
    NoCompletion,
}

pub struct SaveSignal;
pub struct ReleaseSignal;

pub struct SessionServices<'s, 'a, C, W: SaveWorker> {
    pub context: &'s mut C,
    session: &'s mut SaveSession<'a, W::Handle>,
    worker: &'s mut W,
    bank: DescriptorBank,
    variant: StorageVariant,
    status: RawStatus,
}

impl<'s, 'a, C: SessionContext, W: SaveWorker> SessionServices<'s, 'a, C, W> {
    pub fn new(context: &'s mut C, session: &'s mut SaveSession<'a, W::Handle>, worker: &'s mut W,
        bank: DescriptorBank, variant: StorageVariant, cached_status: RawStatus) -> Self {
        Self { context, session, worker, bank, variant, status: cached_status }
    }
}

impl<C: SessionContext, W: SaveWorker> FrameAccess for SessionServices<'_, '_, C, W> {
    fn frame_state(&mut self) -> FrameState { self.context.frame_state() }
    fn subframe_command(&mut self) -> SubframeCommand { self.context.subframe_command() }
    fn extent_preset(&mut self) -> ExtentPreset { self.context.extent_preset() }
    fn extent_layout(&mut self) -> ExtentLayout { self.context.extent_layout() }
    fn write_save_mode(&mut self, bank: DescriptorBank, mode: SaveMode) {
        self.session.set_descriptor_mode(mode.word());
        self.context.write_save_mode(bank, mode);
    }
    fn clear_descriptor_word(&mut self, bank: DescriptorBank) { self.context.clear_descriptor_word(bank) }
}
impl<C: SessionContext, W: SaveWorker> SelectorService for SessionServices<'_, '_, C, W> {
    fn present(&mut self) -> bool { self.context.present() }
    fn save_dispatch(&mut self) -> SaveDispatch { self.context.save_dispatch() }
    fn profile(&mut self) -> ServiceProfile { self.context.profile() }
}
impl<C: SessionContext, W: SaveWorker> MetadataService for SessionServices<'_, '_, C, W> {
    fn prepare_metadata(&mut self, pass: MetadataPass) { self.context.prepare_metadata(pass) }
}
impl<C: SessionContext, W: SaveWorker> ExtentService for SessionServices<'_, '_, C, W> {
    fn set_extent_preset(&mut self, preset: ExtentPreset) { self.context.set_extent_preset(preset) }
    fn name_extent(&mut self, bank: DescriptorBank) { self.context.name_extent(bank) }
    fn copy_extent_name(&mut self, bank: DescriptorBank) { self.context.copy_extent_name(bank) }
}
impl<C: SessionContext, W: SaveWorker> StorageService for SessionServices<'_, '_, C, W> {
    type Error = SessionError<W::Error>;
    type SaveSignal = SaveSignal;
    type ReleaseSignal = ReleaseSignal;

    fn sample_cached_state(&mut self) { self.context.sample_cached_state() }
    fn start(&mut self, variant: StorageVariant, bank: DescriptorBank, _: SaveSignal) -> Result<(), Self::Error> {
        if variant != self.variant || bank != self.bank { return Err(SessionError::WrongDescriptor); }
        self.session.start(self.worker).map_err(SessionError::Machine)
    }
    fn register_release(&mut self, _: ReleaseSignal) -> Result<(), Self::Error> {
        self.session.cancel(self.worker).map_err(SessionError::Machine)?;
        Ok(())
    }
}
impl<C: SessionContext, W: SaveWorker> TaskService for SessionServices<'_, '_, C, W> {
    fn stage(&mut self, point: StagePoint) { self.context.stage(point) }
    fn current_task(&mut self) -> Option<TaskId> { self.context.current_task() }
    fn set_save_task(&mut self, slot: SaveTaskSlot, task: Option<TaskId>) { self.context.set_save_task(slot, task) }

    fn wait(&mut self, mask: WaitMask, _: WaitTimeout) -> Result<SaveFlags, Self::Error> {
        loop {
            if mask == WaitMask::PHASE_ONE {
                if let Some(code) = self.session.result() {
                    self.status = RawStatus::from_completion(CompletionCode(code));
                    let interruption = if self.context.interrupted() { SaveFlags::INTERRUPTION } else { 0 };
                    return Ok(SaveFlags::from_word(SignalMask::COMPLETION.word() | interruption));
                }
            } else if self.session.cancel_finished() {
                return Ok(SaveFlags::from_word(SignalMask::COMPLETION.word()));
            }
            if !self.session.advance(self.worker).map_err(SessionError::Machine)? {
                return Err(SessionError::NoCompletion);
            }
        }
    }
}
impl<C: SessionContext, W: SaveWorker> CompletionState for SessionServices<'_, '_, C, W> {
    fn save_status(&mut self) -> RawStatus { self.status }
    fn save_completion(&self) -> SaveSignal { SaveSignal }
    fn release_completion(&self) -> ReleaseSignal { ReleaseSignal }
}
