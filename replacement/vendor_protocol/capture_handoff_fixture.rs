use super::{Frame, FailingVolume, Layout, PreparedFrame, Profile};
use xm1_develop_save::still_output::{FinalizedJpeg, JpegPart, OutputError, OutputExtent};
use xm1_save_file_machine::machine::{SaveSessionError, WorkerCompletion};
use xm1_save_portable::{contract::RawStatus, session::SessionError};
use xm1_sector_save::{FrameNumber, NumberPair, NumberedSaveOwner, NumberingError, SectorSaveError,
    capture_save::{CaptureError, CaptureIdentity, CaptureOutputLease, CapturePhase, CaptureTransaction, LeaseDisposition, ProducerCompletion}};
use xm1_vendor_protocol::{filesystem_catalog::{Drive, MediaPath}, filesystem_format::SectorCount,
    filesystem_mount::mount_fat16, filesystem_runtime::{HostVolume, SectorIo}, filesystem_worker::SectorFileWorker};

type Identity = CaptureIdentity<u32, u32, u32>;
const KEY: Identity = CaptureIdentity { frame: 11, permission: 23, operation: 29 };
const PRIOR: NumberPair = NumberPair { directory: 100, file: 3 };

struct Guarded<'a> { source: &'a [u8], backing: [Vec<u8>; 3], lengths: [usize; 3] }
impl<'a> Guarded<'a> {
    fn new(source: &'a [u8]) -> Self {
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
    fn extent(&self, part: usize) -> OutputExtent<'_> {
        OutputExtent { storage: Some(&self.backing[part][7..]), bytes: self.lengths[part] as u32 }
    }
    fn descriptor(&self) -> FinalizedJpeg<'_> {
        FinalizedJpeg::checked(self.extent(0), self.extent(1), self.extent(2)).unwrap()
    }
    fn verify_returned(&self, descriptor: FinalizedJpeg<'_>) {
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

fn primary_header<'lease, 'data>(key: Identity) -> CaptureTransaction<'lease, 'data, Identity> {
    let mut transaction = CaptureTransaction::from_admitted(key);
    transaction.primary_completed(&key, ProducerCompletion::Succeeded).unwrap();
    transaction.header_completed(&key, ProducerCompletion::Succeeded).unwrap();
    transaction
}

fn controls<I: SectorIo>(worker: &mut SectorFileWorker<'_, I>, guarded: &Guarded<'_>) {
    let missing = OutputExtent { storage: None, bytes: 0 };
    let zero = OutputExtent { storage: Some(&[]), bytes: 0 };
    let too_long = OutputExtent { storage: guarded.extent(1).storage, bytes: u32::MAX };
    assert!(matches!(FinalizedJpeg::checked(missing, guarded.extent(1), guarded.extent(2)), Err(OutputError::Missing(JpegPart::Header))));
    assert!(matches!(FinalizedJpeg::checked(guarded.extent(0), missing, guarded.extent(2)), Err(OutputError::Missing(JpegPart::Scan))));
    assert!(matches!(FinalizedJpeg::checked(guarded.extent(0), guarded.extent(1), missing), Err(OutputError::Missing(JpegPart::Final))));
    assert!(matches!(FinalizedJpeg::checked(guarded.extent(0), zero, guarded.extent(2)), Err(OutputError::Empty(JpegPart::Scan))));
    assert!(matches!(FinalizedJpeg::checked(guarded.extent(0), guarded.extent(1), zero), Err(OutputError::Empty(JpegPart::Final))));
    assert!(matches!(FinalizedJpeg::checked(guarded.extent(0), too_long, guarded.extent(2)), Err(OutputError::OutsideBacking(JpegPart::Scan))));
    let mut profile = Profile::new(PRIOR);
    let mut owner = NumberedSaveOwner::new(worker, &mut profile, FrameNumber::Continuous);
    let mut context = PreparedFrame::new(false);
    let mut never_report = |_| panic!("unexpected control media report");
    let mut offered = CaptureOutputLease::offer(KEY, guarded.descriptor());
    {
        let mut transaction = CaptureTransaction::from_admitted(KEY);
        assert_eq!(transaction.header_completed(&KEY, ProducerCompletion::Succeeded), Err(CaptureError::WrongPhase));
        for different in [Identity { frame: 12, ..KEY }, Identity { permission: 24, ..KEY }, Identity { operation: 30, ..KEY }] {
            assert_eq!(transaction.primary_completed(&different, ProducerCompletion::Succeeded), Err(CaptureError::WrongIdentity));
        }
        assert!(matches!(transaction.save(&mut owner, &mut context, &mut never_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        transaction.primary_completed(&KEY, ProducerCompletion::Succeeded).unwrap();
        assert_eq!(transaction.primary_completed(&KEY, ProducerCompletion::Succeeded), Err(CaptureError::WrongPhase));
        assert_eq!(transaction.finalized(&mut offered), Err(CaptureError::WrongPhase));
        assert!(matches!(transaction.save(&mut owner, &mut context, &mut never_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        assert_eq!(transaction.header_completed(&Identity { operation: 30, ..KEY }, ProducerCompletion::Succeeded), Err(CaptureError::WrongIdentity));
        transaction.header_completed(&KEY, ProducerCompletion::Succeeded).unwrap();
        assert!(matches!(transaction.save(&mut owner, &mut context, &mut never_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        transaction.finalization_failed(&KEY).unwrap();
        assert_eq!(transaction.phase(), CapturePhase::Failed);
        assert_eq!(transaction.header_completed(&KEY, ProducerCompletion::Succeeded), Err(CaptureError::WrongPhase));
    }
    assert_eq!(offered.disposition(), LeaseDisposition::Offered);
    guarded.verify_returned(offered.handback().unwrap());
    assert!(matches!(offered.handback(), Err(CaptureError::LeaseUnavailable)));
    for primary_failure in [true, false] {
        let mut transaction = CaptureTransaction::<Identity>::from_admitted(KEY);
        transaction.primary_completed(&KEY, if primary_failure { ProducerCompletion::Failed } else { ProducerCompletion::Succeeded }).unwrap();
        if !primary_failure { transaction.header_completed(&KEY, ProducerCompletion::Failed).unwrap(); }
        assert_eq!(transaction.phase(), CapturePhase::Failed);
        assert!(matches!(transaction.save(&mut owner, &mut context, &mut never_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        assert_eq!(transaction.header_completed(&KEY, ProducerCompletion::Succeeded), Err(CaptureError::WrongPhase));
    }
    let mut wrong = CaptureOutputLease::offer(Identity { permission: 24, ..KEY }, guarded.descriptor());
    let mut late = CaptureOutputLease::offer(KEY, guarded.descriptor());
    {
        let mut transaction = primary_header(KEY);
        assert_eq!(transaction.finalized(&mut wrong), Err(CaptureError::WrongIdentity));
        transaction.cancel().unwrap();
        assert_eq!(transaction.header_completed(&KEY, ProducerCompletion::Succeeded), Err(CaptureError::WrongPhase));
        assert_eq!(transaction.finalized(&mut late), Err(CaptureError::WrongPhase));
        assert!(matches!(transaction.save(&mut owner, &mut context, &mut never_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
    }
    guarded.verify_returned(wrong.handback().unwrap());
    guarded.verify_returned(late.handback().unwrap());
    let mut cancelled = CaptureOutputLease::offer(KEY, guarded.descriptor());
    {
        let mut transaction = primary_header(KEY);
        transaction.finalized(&mut cancelled).unwrap();
        transaction.cancel().unwrap();
        assert_eq!(transaction.cancel(), Err(CaptureError::WrongPhase));
        assert!(matches!(transaction.save(&mut owner, &mut context, &mut never_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
    }
    assert_eq!(cancelled.disposition(), LeaseDisposition::Returnable);
    guarded.verify_returned(cancelled.handback().unwrap());
    assert!(matches!(cancelled.handback(), Err(CaptureError::LeaseUnavailable)));
    assert!(context.completed.is_none() && !context.advanced && context.one.is_none() && context.two.is_none());
    drop(owner);
    assert_eq!(profile.pair, PRIOR);
    assert!(profile.writes.is_empty());
    assert_eq!((profile.reads, profile.resets), (0, 0));
    println!("capture controls: mismatched operation/frame/permission, withheld header/finalization, failed primary/header/finalization, omitted/empty/oversized extents, late and cancelled completion; no number reservation or save, exact once return");
}

pub(super) fn run(image: &mut [u8], layout: Layout, frames: &[Frame], operation: &str) {
    let backing = SectorCount(u32::try_from(image.len()/512).unwrap());
    let drive = Drive::parse(b'A').unwrap();
    if matches!(operation, "capture-short-write" | "capture-close-failed") {
        let fail_flush = operation == "capture-close-failed";
        let guarded = Guarded::new(&frames[0].bytes);
        let sector = usize::from(layout.sector_bytes);
        let mut volume = FailingVolume { medium: HostVolume::adopt(image, layout.sector_bytes).unwrap(),
            first_data: &frames[0].bytes[..sector], fail_write: (!fail_flush).then_some(&frames[0].bytes[sector..2*sector]),
            seen_first: false, fail_flush, refused: false };
        let catalog = mount_fat16(&mut volume, backing, drive).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        let mut profile = Profile::new(PRIOR);
        let mut lease = CaptureOutputLease::offer(KEY, guarded.descriptor());
        let handle = {
            let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, FrameNumber::Continuous);
            let mut transaction = primary_header(KEY);
            transaction.finalized(&mut lease).unwrap();
            let mut context = PreparedFrame::new(false);
            let observation = transaction.save(&mut owner, &mut context, |_| panic!("unexpected media report"), RawStatus(2)).unwrap();
            assert!(observation.saved_path.is_none() && context.completed.is_none());
            assert_eq!(transaction.cancel(), Err(CaptureError::WrongPhase));
            if fail_flush {
                assert_eq!(observation.result, Ok(2));
                assert_eq!(observation.completion, Some(-3));
                assert!(!observation.registered && context.advanced);
                assert_eq!(observation.handle, None);
                assert_eq!(transaction.phase(), CapturePhase::Finished);
                None
            } else {
                assert_eq!(observation.result, Err(SessionError::Machine(SaveSessionError::Worker(SectorSaveError::ReleaseUnavailable))));
                assert!(matches!(observation.last_completion, Some(WorkerCompletion::Written(reply)) if reply.status != 0 && reply.value == sector as u32));
                assert!(observation.registered && observation.completion.is_none() && !context.advanced);
                assert_eq!(transaction.phase(), CapturePhase::Unresolved);
                Some(observation.handle.unwrap())
            }
        };
        assert!(worker.catalog().io().refused);
        if let Some(handle) = handle {
            assert_eq!(lease.disposition(), LeaseDisposition::Unresolved);
            assert!(matches!(lease.handback(), Err(CaptureError::LeaseUnavailable)));
            assert!(matches!(lease.handback(), Err(CaptureError::LeaseUnavailable)));
            assert_eq!(worker.stat(handle).unwrap().position, sector as u64);
            let mut fresh = NumberedSaveOwner::new(&mut worker, &mut profile, FrameNumber::Continuous);
            assert_eq!(fresh.select(), Err(NumberingError::OutstandingSave));
            let other_guarded = Guarded::new(&frames[1].bytes);
            let other_key = Identity { operation: KEY.operation + 1, ..KEY };
            let mut other = CaptureOutputLease::offer(other_key, other_guarded.descriptor());
            {
                let mut transaction = primary_header(other_key);
                transaction.finalized(&mut other).unwrap();
                let mut context = PreparedFrame::new(false);
                assert!(matches!(transaction.save(&mut fresh, &mut context, |_| panic!("unexpected media report"), RawStatus(2)),
                    Err(CaptureError::Numbering(NumberingError::OutstandingSave))));
                assert!(context.completed.is_none() && !context.advanced);
            }
            assert_eq!(other.disposition(), LeaseDisposition::Returnable);
            other_guarded.verify_returned(other.handback().unwrap());
            assert!(matches!(lease.handback(), Err(CaptureError::LeaseUnavailable)));
            println!("capture short write: {sector} bytes transferred, unavailable Release keeps producer lease unresolved after transaction/facade destruction; repeated reclaim denied and handle still live; new unsubmitted lease returned separately");
        } else {
            assert_eq!(lease.disposition(), LeaseDisposition::Returnable);
            guarded.verify_returned(lease.handback().unwrap());
            assert!(matches!(lease.handback(), Err(CaptureError::LeaseUnavailable)));
            println!("capture close refusal: actual retired failed completion, no saved path, producer lease returned exactly once");
        }
        assert_eq!(profile.pair, PRIOR);
        assert!(profile.writes.is_empty());
        return;
    }
    let mut volume = HostVolume::adopt(image, layout.sector_bytes).unwrap();
    let catalog = mount_fat16(&mut volume, backing, drive).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    if operation == "capture-controls" {
        controls(&mut worker, &Guarded::new(&frames[0].bytes));
        return;
    }
    let interrupted = operation == "capture-interrupted";
    let mut profile = Profile::new(PRIOR);
    let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, FrameNumber::Continuous);
    for (index, frame) in frames.iter().enumerate() {
        let guarded = Guarded::new(&frame.bytes);
        let key = Identity { operation: KEY.operation + index as u32, ..KEY };
        let mut lease = CaptureOutputLease::offer(key, guarded.descriptor());
        let expected = NumberPair { directory: 100, file: 4 + index as u16 };
        {
            let mut transaction = primary_header(key);
            transaction.finalized(&mut lease).unwrap();
            let mut context = PreparedFrame::new(interrupted);
            let observation = transaction.save(&mut owner, &mut context, |_| panic!("unexpected media report"), RawStatus(2)).unwrap();
            assert_eq!(observation.selected.pair(), expected);
            assert_eq!(observation.result, Ok(0));
            assert_eq!(observation.completion, Some(0));
            assert!(!observation.registered && observation.handle.is_none());
            assert_eq!(observation.cancel_finished, interrupted);
            assert_eq!(context.completed, Some(!interrupted));
            if interrupted {
                assert!(observation.saved_path.is_none());
                assert!(matches!(observation.last_completion, Some(WorkerCompletion::Deleted(reply)) if reply.status == 0));
            } else {
                let path = observation.saved_path.unwrap();
                assert_eq!(path.as_str(), format!("A:/DCIM/100_FUJI/DSCF{:04}.JPG", expected.file));
                assert!(matches!(observation.last_completion, Some(WorkerCompletion::Closed(reply)) if reply.status == 0));
            }
            assert_eq!(transaction.phase(), CapturePhase::Finished);
            assert!(matches!(transaction.save(&mut owner, &mut context, |_| panic!("duplicate save"), RawStatus(2)), Err(CaptureError::WrongPhase)));
        }
        assert_eq!(lease.disposition(), LeaseDisposition::Returnable);
        guarded.verify_returned(lease.handback().unwrap());
        assert!(matches!(lease.handback(), Err(CaptureError::LeaseUnavailable)));
        println!("capture operation {}: exact three bounded guarded extents, retired {} and once-only producer handback", key.operation, if interrupted { "interrupted delete" } else { "numbered close" });
    }
    drop(owner);
    assert_eq!(profile.writes.len(), frames.len());
    assert_eq!(profile.reads, frames.len());
    assert_eq!(profile.pair.file, 3 + frames.len() as u16);
    for index in 0..frames.len() {
        let path = MediaPath::parse(&format!("A:/DCIM/100_FUJI/DSCF{:04}.JPG", 4 + index)).unwrap();
        assert_eq!(worker.catalog().resolve(&path).is_ok(), !interrupted);
    }
}
