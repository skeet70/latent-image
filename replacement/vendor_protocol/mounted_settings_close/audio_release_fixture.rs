use std::cell::RefCell;
use xm1_power_lifecycle::{application_close::{ApplicationBarrier, ApplicationReleasePort, ApplicationReleaseSession, ApplicationReleaseStep,
    ReleaseDelivery, ReleaseReceipt, ReleaseStartRefusal}, audio_release::{ReleaseCommand, ReleaseDispatch}, primitives::ServiceStatus,
    shutdown::{AudioWaitPending, CompletionDisposition, CompletionSource, KernelStatus, ReleaseContinuation, ReleaseEffects, ReleaseObservation,
        ReleaseWait, RequestId, ShutdownPhase, TransitionToken}};
use xm1_rtos_objects::{FlagPendingReason, FlagWaitSession, FlagWaitStep, WaitOutcome, sim::Sim};
use super::{audio_worker::{AudioWorker, Registration}, BarrierQueue, deliver_initial, reject_foreign_release};

#[derive(Debug, PartialEq, Eq)]
enum LogicalReleaseEffect { Charge, Output, Timers, RegisterAudio, Audio, Wait, Resume, Pins, Publish(RequestId, TransitionToken) }
pub struct ReleaseRig {
    audio: AudioWorker,
    effects: RefCell<Vec<LogicalReleaseEffect>>,
}
impl ReleaseRig {
    pub fn new(scenario: &str) -> Self {
        Self { audio: AudioWorker::new(scenario == "release-ignored-statuses", scenario == "release-audio-destroy-refused"),
            effects: RefCell::new(Vec::new()) }
    }
    fn assert_no_terminal(&self) {
        assert!(self.effects.borrow().iter().all(|effect| !matches!(effect, LogicalReleaseEffect::Pins | LogicalReleaseEffect::Publish(..))));
    }
    fn assert_held(&self) {
        assert!(self.audio.waiting());
        assert_eq!(self.audio.output(), 0x7654_3210);
        self.assert_no_terminal();
    }
}
pub struct LogicalReleaseQueue<'id, 's> {
    scenario: &'s str,
    rig: &'s ReleaseRig,
    wait: Option<FlagWaitSession<'s, Sim>>,
    wait_started: bool,
    pub receipt: Option<ReleaseReceipt<'id>>,
}
impl<'id, 's> LogicalReleaseQueue<'id, 's> {
    pub fn new(scenario: &'s str, rig: &'s ReleaseRig) -> Self {
        Self { scenario, rig, wait: Some(rig.audio.wait()), wait_started: false, receipt: None }
    }
    fn ignored_failures(&self) -> bool { self.scenario == "release-ignored-statuses" }
    fn effect(&self, effect: LogicalReleaseEffect) { self.rig.effects.borrow_mut().push(effect); }
}
impl ReleaseEffects<ReleaseWait> for LogicalReleaseQueue<'_, '_> {
    type AudioRegistration = Registration;
    fn stop_charge(&mut self) -> i32 {
        self.effect(LogicalReleaseEffect::Charge);
        if self.ignored_failures() { -7 } else { 0 }
    }
    fn release_output(&mut self) -> i32 {
        self.effect(LogicalReleaseEffect::Output);
        if self.scenario == "release-output-refused" { -255 } else { 0 }
    }
    fn stop_timers(&mut self) -> i32 {
        self.effect(LogicalReleaseEffect::Timers);
        if self.ignored_failures() { -20 } else { 0 }
    }
    fn register_audio_completion(&mut self) -> Result<Self::AudioRegistration, KernelStatus> {
        self.effect(LogicalReleaseEffect::RegisterAudio);
        if self.scenario == "release-registration-refused" { Err(KernelStatus(-30)) } else { Ok(self.rig.audio.registration()) }
    }
    fn release_audio(&mut self, registration: Self::AudioRegistration) -> i32 {
        self.effect(LogicalReleaseEffect::Audio);
        self.rig.audio.request(registration)
    }
    fn wait_audio_completion(&mut self, observed: &mut u32) -> ReleaseWait {
        self.effect(if self.wait_started { LogicalReleaseEffect::Resume } else { LogicalReleaseEffect::Wait });
        self.wait_started = true;
        assert_eq!(*observed, 0);
        match self.wait.take().expect("one active audio wait").advance() {
            FlagWaitStep::Pending { reason, wait } => {
                self.wait = Some(wait);
                ReleaseWait::Pending(match reason {
                    FlagPendingReason::Waiting => AudioWaitPending::Waiting,
                    FlagPendingReason::Retry => AudioWaitPending::Retry,
                    FlagPendingReason::Corrupt => AudioWaitPending::Corrupt,
                })
            }
            FlagWaitStep::Returned(Ok(WaitOutcome::Satisfied(pattern))) => {
                *observed = pattern.0;
                ReleaseWait::Returned(Ok(()))
            }
            FlagWaitStep::Returned(Ok(outcome)) => ReleaseWait::Returned(Err(KernelStatus(outcome.code()))),
            FlagWaitStep::Returned(Err(status)) => ReleaseWait::Returned(Err(KernelStatus(status.code()))),
        }
    }
    fn release_pins(&mut self) { self.effect(LogicalReleaseEffect::Pins); }
}
impl<'id> ApplicationReleasePort<'id, ReleaseWait> for LogicalReleaseQueue<'id, '_> {
    fn post_release(&mut self, receipt: ReleaseReceipt<'id>) -> Result<(), KernelStatus> {
        self.effect(LogicalReleaseEffect::Publish(receipt.operation(), receipt.token()));
        if self.scenario == "release-post-refused" { return Err(KernelStatus(-20)); }
        assert!(self.receipt.replace(receipt).is_none());
        Ok(())
    }
}
fn pending_release<'a, 'id, R, W>(step: ApplicationReleaseStep<'a, 'id, R, W>) -> ApplicationReleaseSession<'a, 'id, R, W> {
    let ApplicationReleaseStep::Pending { reason: AudioWaitPending::Waiting, session } = step else { panic!("task2 wait must still be linked") };
    session
}
pub fn drive_release<'id>(barrier: &mut ApplicationBarrier<'id>, release: &mut LogicalReleaseQueue<'id, '_>) -> ReleaseObservation {
    let rig = release.rig;
    let ignored = release.ignored_failures();
    let destroy_refused = release.scenario == "release-audio-destroy-refused";
    assert_eq!(rig.audio.pattern(), 0);
    let step = barrier.release(release).unwrap();
    let session = match step {
        ApplicationReleaseStep::Returned(observation) => return observation,
        step => pending_release(step),
    };
    rig.assert_held();
    if ignored {
        assert!(rig.audio.queued().is_empty());
        assert_eq!(rig.audio.phase(), 2);
        rig.audio.release_wait_error();
        assert!(!rig.audio.waiting());
        let ApplicationReleaseStep::Returned(observation) = session.resume() else { panic!("released wait failed to return") };
        assert_eq!(rig.audio.output(), 0x7654_3210);
        println!("audio request refused; actual flag deletion released task2 wait with error, no positive flag");
        return observation;
    }
    assert_eq!(rig.audio.queued(), [ReleaseCommand::Request]);
    assert_eq!(rig.audio.phase(), 2);
    let session = pending_release(session.resume());
    rig.assert_held();
    assert_eq!(rig.audio.receive(), ReleaseDispatch::SequenceScheduled(ServiceStatus(0)));
    assert_eq!(rig.audio.phase(), 6);
    assert!(rig.audio.queued().is_empty());
    let session = pending_release(session.resume());
    rig.assert_held();
    rig.audio.wrong_flag();
    assert_eq!(rig.audio.pattern(), 0);
    let session = pending_release(session.resume());
    rig.assert_held();
    rig.audio.wrong_bit();
    assert_eq!(rig.audio.pattern(), 2);
    let session = pending_release(session.resume());
    rig.assert_held();
    for tick in 1..=4 {
        rig.audio.tick();
        if tick < 4 { assert!(rig.audio.queued().is_empty()); }
        rig.assert_held();
    }
    assert_eq!(rig.audio.queued(), [ReleaseCommand::SequenceFinished]);
    let session = pending_release(session.resume());
    rig.assert_held();
    assert_eq!(rig.audio.phase(), 6);
    println!("audio wait held: request and four executor ticks posted SequenceFinished; other flag1 and task2 bit2 did not wake");
    rig.audio.append_residue();
    assert_eq!(rig.audio.receive(), ReleaseDispatch::TaskRetired);
    rig.audio.assert_finished(destroy_refused);
    rig.assert_no_terminal();
    let ApplicationReleaseStep::Returned(observation) = session.resume() else { panic!("actual audio callback did not return task2 wait") };
    assert_eq!(rig.audio.output(), 3);
    observation
}
pub fn assert_release_not_ready<'id>(barrier: &mut ApplicationBarrier<'id>, release: &mut LogicalReleaseQueue<'id, '_>) {
    assert!(matches!(barrier.release(release), Err(ReleaseStartRefusal::BarrierIncomplete)));
    assert_eq!(barrier.release_delivery(), ReleaseDelivery::NotAttempted);
    assert!(release.rig.effects.borrow().is_empty() && release.receipt.is_none());
}
pub fn exercise_release<'id>(barrier: &mut ApplicationBarrier<'id>, release: &mut LogicalReleaseQueue<'id, '_>,
    token: TransitionToken, seed_path: &str, medium_path: &str) {
    use LogicalReleaseEffect::*;
    assert_eq!(barrier.phase(), ShutdownPhase::Releasing);
    let scenario = release.scenario;
    let observation = drive_release(barrier, release);
    let ignored = scenario == "release-ignored-statuses";
    let (continuation, phase) = match scenario {
        "release-output-refused" => (ReleaseContinuation::OutputRefused(KernelStatus(-255)), ShutdownPhase::ReleaseFailed),
        "release-registration-refused" => (ReleaseContinuation::AudioRegistrationRefused { timer_status: 0, error: KernelStatus(-30) }, ShutdownPhase::Releasing),
        _ => (ReleaseContinuation::NotificationAttempted {
            timer_status: if ignored { -20 } else { 0 }, audio_status: if ignored { -255 } else { 0 },
            wait_status: if ignored { Err(KernelStatus(-49)) } else { Ok(()) }, observed: if ignored { 0 } else { 3 },
            publication: if scenario == "release-post-refused" { Err(KernelStatus(-20)) } else { Ok(()) },
        }, ShutdownPhase::CompletionPosted),
    };
    assert_eq!(observation, ReleaseObservation { charge_status: if ignored { -7 } else { 0 }, continuation });
    let mut effects = vec![Charge, Output];
    if scenario != "release-output-refused" {
        effects.extend([Timers, RegisterAudio]);
        if scenario != "release-registration-refused" {
            effects.extend([Audio, Wait]);
            for _ in 0..if ignored { 1 } else { 6 } { effects.push(Resume); }
            effects.extend([Pins, Publish(RequestId(0x816), token)]);
        }
    }
    assert_eq!(*release.rig.effects.borrow(), effects);
    assert_eq!(barrier.phase(), phase);
    let published = observation.publication() == Some(Ok(()));
    let state = if published { ReleaseDelivery::Posted } else { ReleaseDelivery::NotPublished };
    assert_eq!(barrier.release_delivery(), state);
    assert_eq!(release.receipt.is_some(), published);
    assert!(matches!(barrier.release(release), Err(ReleaseStartRefusal::AlreadyAttempted)));
    assert_eq!(*release.rig.effects.borrow(), effects);
    println!("owned logical release: {observation:?}, effects={effects:?}, phase={phase:?}, delivery={state:?}; repeat refused");
    if let Some(receipt) = release.receipt.take() {
        assert_eq!((receipt.operation(), receipt.token()), (RequestId(0x816), token));
        let receipt = if scenario == "changed" { reject_foreign_release(receipt, seed_path, medium_path) } else { receipt };
        assert_eq!(barrier.release_delivery(), ReleaseDelivery::Posted);
        barrier.receive_release(receipt).unwrap();
        assert_eq!(barrier.release_delivery(), ReleaseDelivery::Received);
        assert_eq!(barrier.phase(), phase);
        assert!(matches!(barrier.release(release), Err(ReleaseStartRefusal::AlreadyAttempted)));
        assert_eq!(*release.rig.effects.borrow(), effects);
        println!("owned final 0x816 delivery consumed once by its origin; distinct from service and persistence success");
    }
    let mut queue = BarrierQueue::new("changed");
    assert_eq!(deliver_initial(barrier, CompletionSource::Settings, &mut queue).disposition, CompletionDisposition::Late);
    assert_eq!(queue.late, [(CompletionSource::Settings, token)]);
    assert!(queue.attempts.is_empty() && release.receipt.is_none());
    assert_eq!(*release.rig.effects.borrow(), effects);
    println!("late barrier delivery after logical release attempt: no release replay or new receipt");
}
