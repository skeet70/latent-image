//! Host-only consumer of a separately formatted FAT16 image.

use std::cell::Cell;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use xm1_vendor_protocol::filesystem_catalog::{Catalog, CatalogError, CreateKind, Drive, Entry, EntryName, MediaPath};
use xm1_vendor_protocol::filesystem_file_cpu::{CloseCompletion, FileCpu, FileError, OpenMode, SeekFrom, WriteOutcome};
use xm1_vendor_protocol::filesystem_format::{FormatError, Layout, Sector, SectorCount};
use xm1_vendor_protocol::filesystem_mount::mount_fat16;
use xm1_vendor_protocol::filesystem_runtime::HostVolume;
use xm1_vendor_protocol::playback_browse::{Direction, MountedPhotoPlayback, PhotoSource, PlaybackBrowse};
use xm1_vendor_protocol::media_parser::{ExifDate, ExifDates, ExifExposure, ExifRational};
use xm1_develop_save::SaveRequest;
use xm1_save_file_machine::machine::{SaveSessionError, WorkerCompletion};
use xm1_save_portable::{contract::*, session::SessionError};
use xm1_sector_save::{FrameNumber, NumberPair, NumberedSaveOwner, NumberingError, SectorSaveError};
use xm1_vendor_protocol::filesystem_runtime::SectorIo;
use xm1_vendor_protocol::filesystem_worker::{
    completion::{translate, RawStatus as FileStatus}, FileCompletion, FileRequest, PlaybackFileService, SectorFileWorker, WorkerReply,
    PlaybackDispatchOwner, PlaybackDispatchError as DispatchError, PlaybackPostError,
};
mod save_fixture_support;
mod profile_fixture;
mod profile_fixture_support;
mod capture_handoff_fixture;
use save_fixture_support::{PreparedFrame, Profile, save_one};

struct Frame {
    name: EntryName,
    dimensions: (u32, u32),
    bytes: Vec<u8>,
    capture_rgb: Option<Vec<u8>>,
}

fn regular_file(path: &str) -> Vec<u8> {
    assert!(fs::metadata(path).unwrap().is_file(), "fixture must be an ordinary file");
    fs::read(path).unwrap()
}

fn number(value: &str) -> u32 { value.parse().unwrap() }

fn mounted_layout(image: &mut [u8]) -> Layout {
    assert_eq!(image.len() % 512, 0);
    let backing = SectorCount(u32::try_from(image.len() / 512).unwrap());
    let mut volume = HostVolume::adopt(image, 512).unwrap();
    mount_fat16(&mut volume, backing, Drive::parse(b'A').unwrap()).unwrap().layout()
}

fn read_frame(browse: &PlaybackBrowse, catalog: &mut Catalog<'_, HostVolume<'_>>, files: &mut FileCpu,
    frame: &Frame, protected: bool) -> (ExifDates, ExifExposure) {
    let mut photo = browse.inspect_current(catalog, files, &mut [0; 32]).unwrap();
    assert_eq!(photo.entry().name, frame.name);
    assert_eq!(photo.entry().attributes.protected(), protected);
    assert_eq!(photo.entry().size.0, frame.bytes.len() as u64);
    let info = photo.information();
    assert_eq!((info.image_width, info.image_height), frame.dimensions);
    let recorded = (info.exif_dates, info.exif_exposure);
    let mut reader = photo.open_source(PhotoSource::Full).unwrap();
    let mut output = [0; 777];
    let mut at = 0;
    while at < frame.bytes.len() {
        let count = reader.read(&mut output).unwrap();
        assert_ne!(count, 0);
        assert_eq!(&output[..count], &frame.bytes[at..at + count]);
        at += count;
    }
    assert_eq!(reader.read(&mut output), Err(FileError::EndOfFile));
    let closed = reader.close().unwrap();
    assert_eq!(closed.status, 0);
    drop(photo);
    assert_eq!(files.stat(closed.handle), Err(FileError::InvalidHandle));
    recorded
}

type FixturePlayback<'w, 'a, 'i> = PlaybackFileService<'w, 'a, HostVolume<'i>>;

fn completed(playback: &mut FixturePlayback<'_, '_, '_>, request: FileRequest<'_>) -> FileCompletion {
    let mut response = None;
    playback.submit(request, |completion| response = Some(completion));
    response.expect("file-service completion")
}

fn select(playback: &mut FixturePlayback<'_, '_, '_>, path: &MediaPath) -> Entry {
    let FileCompletion::Selected(reply) = completed(playback, FileRequest::Select(path)) else { panic!("selection completion"); };
    assert_eq!(reply.status, Ok(translate(FileStatus(0))));
    assert_eq!(playback.selected_path(), Some(path));
    reply.value.unwrap()
}

fn read_selected(playback: &mut FixturePlayback<'_, '_, '_>, frame: &Frame) {
    let FileCompletion::Opened(reply) = completed(playback, FileRequest::OpenRead) else { panic!("open completion"); };
    assert_eq!(reply.status, Ok(translate(FileStatus(0))));
    let mut output = [0; 777];
    let mut at = 0;
    while at < frame.bytes.len() {
        let FileCompletion::Read(reply) = completed(playback, FileRequest::Read { output: &mut output })
            else { panic!("read completion"); };
        assert_eq!(reply.status, Ok(translate(FileStatus(0))));
        let count = reply.value as usize;
        assert_eq!(count, output.len().min(frame.bytes.len() - at));
        assert_eq!(&output[..count], &frame.bytes[at..at + count]);
        at += count;
    }
    assert_eq!(completed(playback, FileRequest::Read { output: &mut output }),
        FileCompletion::Read(WorkerReply {
            value: 0, status: Ok(translate(FileStatus(FileError::EndOfFile.status()))),
        }));
    assert_eq!(completed(playback, FileRequest::Close),
        FileCompletion::Closed(WorkerReply { value: 0, status: Ok(translate(FileStatus(0))) }));
    assert_eq!(completed(playback, FileRequest::Read { output: &mut output }),
        FileCompletion::Read(WorkerReply {
            value: 0, status: Ok(translate(FileStatus(FileError::InvalidHandle.status()))),
        }));
}

fn typed_requests(image: &mut [u8], layout: Layout, frames: &[Frame], cancel_protection: Option<&MediaPath>) {
    let directory = MediaPath::parse("A:/DCIM/100_FUJI").unwrap();
    let mut volume = HostVolume::adopt(image, 512).unwrap();
    let catalog = Catalog::new(&mut volume, layout, directory.drive()).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let mut playback = worker.playback();
    for frame in frames {
        let path = directory.join(&frame.name).unwrap();
        assert_eq!(select(&mut playback, &path).name, frame.name);
        read_selected(&mut playback, frame);
    }
    if let Some(target_path) = cancel_protection {
        // The selection command is independently supplied by the test driver.
        // Expected frames only serve as the oracle for the resolved identity.
        let before = select(&mut playback, target_path);
        let target = frames.iter().find(|frame| frame.name == before.name).unwrap();
        let FileCompletion::Protected(reply) = completed(&mut playback, FileRequest::Protect { protected: true, cancelled: true })
            else { panic!("protection completion"); };
        assert_eq!(reply.status, Ok(translate(FileStatus(FileError::Cancelled.status()))));
        assert_eq!(reply.value, None);
        // Also put the production deferred command through the independent
        // whole-image cancellation oracle, without dispatching it.
        {
            let owner = PlaybackDispatchOwner::new();
            let mut slot = playback.dispatch_slot(&owner);
            let ticket = slot.post(FileRequest::Protect { protected: true, cancelled: false }).unwrap();
            assert_eq!(slot.receive(ticket).unwrap_err(), DispatchError::PendingDispatch);
            assert!(matches!(slot.cancel(ticket).unwrap(), FileRequest::Protect { protected: true, cancelled: false }));
            assert_eq!(slot.dispatch_one(ticket), Err(DispatchError::Empty));
        }
        assert_eq!(playback.selected_path(), Some(target_path));
        read_selected(&mut playback, target);
        drop(playback);
        let after = worker.catalog().resolve(target_path).unwrap();
        assert_eq!(after, before);
        println!("posted protection cancelled before dispatch; immediate cancellation translation retained; selected record unchanged");
    }
}

// Sector accounting and direct observation of the actual selected FAT record's
// attribute byte, without issuing any additional sector reads.
struct ObservedVolume<'a, 'c> {
    medium: HostVolume<'a>,
    activity: &'c Cell<[usize; 3]>,
    attribute: &'c Cell<u8>,
    offset: usize,
}
impl SectorIo for ObservedVolume<'_, '_> {
    fn sector_bytes(&self) -> u16 { self.medium.sector_bytes() }
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        let [reads, writes, flushes] = self.activity.get();
        self.activity.set([reads + 1, writes, flushes]);
        self.medium.read(sector, output)
    }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        let [reads, writes, flushes] = self.activity.get();
        self.activity.set([reads, writes + 1, flushes]);
        self.medium.write(sector, bytes)?;
        self.attribute.set(self.medium.bytes()[self.offset]);
        Ok(())
    }
    fn flush(&mut self) -> Result<(), FormatError> {
        let [reads, writes, flushes] = self.activity.get();
        self.activity.set([reads, writes, flushes + 1]);
        self.medium.flush()
    }
}

fn posted_requests(image: &mut [u8], layout: Layout, frame: &Frame, other_frame: &Frame, target: &MediaPath, protected: bool) {
    let directory = MediaPath::parse("A:/DCIM/100_FUJI").unwrap();
    let entry = {
        let mut volume = HostVolume::adopt(image, 512).unwrap();
        Catalog::new(&mut volume, layout, directory.drive()).unwrap().resolve(target).unwrap()
    };
    let offset = entry.location.sector.0 as usize * 512 + entry.location.offset as usize + 11;
    let attribute = Cell::new(image[offset]);
    let initial_attribute = attribute.get();
    assert_ne!(initial_attribute & 1 != 0, protected);
    let activity = Cell::new([0; 3]);
    let mut volume = ObservedVolume { medium: HostVolume::adopt(image, 512).unwrap(), activity: &activity, attribute: &attribute, offset };
    let catalog = Catalog::new(&mut volume, layout, directory.drive()).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let other_path = directory.join(&other_frame.name).unwrap();
    let other = {
        let (catalog, files) = worker.file_context();
        let entry = catalog.resolve(&other_path).unwrap();
        let handle = files.open(catalog.io(), entry, OpenMode::Read).unwrap();
        let mut bytes = [0; 17];
        assert_eq!(files.read(catalog.io(), handle, &mut bytes), Ok(bytes.len()));
        assert_eq!(bytes, other_frame.bytes[..17]);
        handle
    };
    let other_stat = worker.stat(other).unwrap();
    let owner = PlaybackDispatchOwner::new();
    let foreign_owner = PlaybackDispatchOwner::new();
    let success = Ok(translate(FileStatus(0)));
    let changed_entry;
    {
        let mut play = MountedPhotoPlayback::open(&mut worker, directory, None).unwrap();
        while play.current().unwrap() != Some(entry) {
            play.step(Direction::Previous).unwrap().expect("explicit target in actual cursor");
        }
        let foreign_ticket = {
            let mut file = play.selected_file(|reply| assert_eq!(reply, FileCompletion::Selected(WorkerReply { value: Some(entry), status: success }))).unwrap();
            let baseline = activity.get();
            let mut slot = file.dispatch_slot(&foreign_owner);
            let ticket = slot.post_protect(protected).unwrap();
            assert!(matches!(slot.cancel(ticket).unwrap(), FileRequest::Protect { protected: requested, cancelled: false } if requested == protected));
            assert_eq!(activity.get(), baseline);
            ticket
        };
        let stale = {
            let mut file = play.selected_file(|reply| assert_eq!(reply, FileCompletion::Selected(WorkerReply { value: Some(entry), status: success }))).unwrap();
            assert_eq!(file.selected_path(), Some(target));
            let baseline = activity.get();
            let mut slot = file.dispatch_slot(&owner);
            let ticket = slot.post_protect(protected).unwrap();
            // Foreign owner has the same first serial, but no authority here.
            assert_eq!(slot.dispatch_one(foreign_ticket), Err(DispatchError::WrongOperation));
            assert_eq!(slot.receive(foreign_ticket).unwrap_err(), DispatchError::WrongOperation);
            assert_eq!(slot.cancel(foreign_ticket).unwrap_err(), DispatchError::WrongOperation);
            assert_eq!(slot.receive(ticket).unwrap_err(), DispatchError::PendingDispatch);
            assert_eq!(activity.get(), baseline);
            assert_eq!(attribute.get(), initial_attribute);
            let mut moved_slot = slot;
            moved_slot.dispatch_one(ticket).unwrap();
            let dispatched = activity.get();
            assert!(dispatched[0] > baseline[0]);
            assert_eq!(dispatched[1..], [baseline[1] + 1, baseline[2] + 1]);
            assert_eq!(attribute.get(), initial_attribute ^ 1);
            assert!(matches!(moved_slot.post_protect(!protected), Err(PlaybackPostError::Busy(FileRequest::Protect { protected: requested, cancelled: false })) if requested == !protected));
            assert_eq!(moved_slot.receive(foreign_ticket).unwrap_err(), DispatchError::WrongOperation);
            assert_eq!(moved_slot.cancel(ticket).unwrap_err(), DispatchError::TooLate);
            assert_eq!(moved_slot.dispatch_one(ticket), Err(DispatchError::TooLate));
            let mut receiving_slot = moved_slot;
            let receipt = receiving_slot.receive(ticket).unwrap();
            assert!(receipt.output.is_none());
            let FileCompletion::Protected(reply) = receipt.completion else { panic!("protection receipt"); };
            assert_eq!(reply.status, success);
            let changed = reply.value.unwrap();
            assert_eq!((changed.name, changed.location, changed.attributes.raw()), (frame.name, entry.location, u16::from(initial_attribute ^ 1)));
            changed_entry = changed;
            assert_eq!(receiving_slot.receive(ticket).unwrap_err(), DispatchError::Empty);
            assert_eq!(activity.get(), dispatched);
            println!("posted protection: withheld sector I/O {:?}, dispatched delta {:?}, lasting attribute {:02x}->{:02x} before receipt; foreign/duplicate receipt and late cancel no extra I/O",
                [0; 3], core::array::from_fn::<_, 3, _>(|at| dispatched[at] - baseline[at]), initial_attribute, attribute.get());
            ticket
        };
        // Reborrow the very same cursor identity in a later visit; its old
        // ticket is stale even though this selected path is unchanged.
        assert_eq!(play.current().unwrap(), Some(changed_entry));
        {
            let mut file = play.selected_file(|reply| assert!(matches!(reply, FileCompletion::Selected(reply) if reply.status == success))).unwrap();
            let open_ticket = {
                let mut slot = file.dispatch_slot(&owner);
                let baseline = activity.get();
                let ticket = slot.post_open_read().unwrap();
                assert_eq!(slot.dispatch_one(stale), Err(DispatchError::WrongOperation));
                assert_eq!(slot.receive(stale).unwrap_err(), DispatchError::WrongOperation);
                assert_eq!(slot.cancel(stale).unwrap_err(), DispatchError::WrongOperation);
                assert_eq!(activity.get(), baseline);
                slot.dispatch_one(ticket).unwrap();
                assert_eq!(slot.receive(ticket).unwrap().completion, FileCompletion::Opened(WorkerReply { value: (), status: success }));
                ticket
            };
            let mut at = 0;
            let stream_baseline = activity.get();
            while at < frame.bytes.len() {
                let mut backing = [0xa5; 793];
                let mut incoming = [0x5a; 23];
                let ptr = backing[7..784].as_ptr();
                let incoming_ptr = incoming.as_ptr();
                let mut slot = file.dispatch_slot(&owner);
                let baseline = activity.get();
                let cancelled = slot.post_read(&mut backing[7..784]).unwrap();
                let PlaybackPostError::Busy(FileRequest::Read { output }) = slot.post_read(&mut incoming).unwrap_err() else { panic!("busy lease"); };
                assert_eq!(output.as_ptr(), incoming_ptr);
                assert_eq!(output, [0x5a; 23]);
                let FileRequest::Read { output } = slot.cancel(cancelled).unwrap() else { panic!("cancelled lease"); };
                assert_eq!(output.as_ptr(), ptr);
                assert_eq!(output, [0xa5; 777]);
                let ticket = slot.post_read(output).unwrap();
                assert_eq!(slot.dispatch_one(cancelled), Err(DispatchError::WrongOperation));
                assert_eq!(slot.receive(ticket).unwrap_err(), DispatchError::PendingDispatch);
                assert_eq!(activity.get(), baseline);
                slot.dispatch_one(ticket).unwrap();
                let dispatched = activity.get();
                assert_eq!(dispatched[1..], baseline[1..]);
                assert_eq!(slot.receive(open_ticket).unwrap_err(), DispatchError::WrongOperation);
                assert_eq!(slot.receive(foreign_ticket).unwrap_err(), DispatchError::WrongOperation);
                assert_eq!(slot.cancel(ticket).unwrap_err(), DispatchError::TooLate);
                assert_eq!(slot.dispatch_one(ticket), Err(DispatchError::TooLate));
                assert!(matches!(slot.post_close(), Err(PlaybackPostError::Busy(FileRequest::Close))));
                let receipt = slot.receive(ticket).unwrap();
                let count = (frame.bytes.len() - at).min(777);
                assert_eq!(receipt.completion, FileCompletion::Read(WorkerReply { value: count as u32, status: success }));
                let output = receipt.output.unwrap();
                assert_eq!(output.as_ptr(), ptr);
                assert_eq!(&output[..count], &frame.bytes[at..at + count]);
                assert!(output[count..].iter().all(|&byte| byte == 0xa5));
                assert_eq!(slot.receive(ticket).unwrap_err(), DispatchError::Empty);
                assert_eq!(activity.get(), dispatched);
                drop(slot);
                assert_eq!(&backing[..7], &[0xa5; 7]);
                assert_eq!(&backing[784..], &[0xa5; 9]);
                at += count;
            }
            // Some individual reads can hit the existing sector cache.
            assert!(activity.get()[0] > stream_baseline[0]);
            let mut eof = [0xa5; 1];
            let mut retired = [0xa5; 1];
            {
                let mut slot = file.dispatch_slot(&owner);
                let ticket = slot.post_read(&mut eof).unwrap();
                slot.dispatch_one(ticket).unwrap();
                let receipt = slot.receive(ticket).unwrap();
                assert_eq!(receipt.completion, FileCompletion::Read(WorkerReply { value: 0, status: Ok(translate(FileStatus(FileError::EndOfFile.status()))) }));
                assert_eq!(receipt.output.unwrap(), [0xa5]);
                // A cancelled seek must leave the EOF cursor and sector activity unchanged.
                let start = frame.bytes.len() / 2;
                let baseline = activity.get();
                let cancelled = slot.post_seek(SeekFrom::Start(0)).unwrap();
                assert!(matches!(slot.cancel(cancelled).unwrap(), FileRequest::Seek(SeekFrom::Start(0))));
                assert_eq!(activity.get(), baseline);
                let mut still_eof = [0xa5; 1];
                drop(slot);
                file.read(&mut still_eof, |reply| assert_eq!(reply,
                    FileCompletion::Read(WorkerReply { value: 0, status: Ok(translate(FileStatus(FileError::EndOfFile.status()))) })));
                assert_eq!(still_eof, [0xa5]);
                let mut slot = file.dispatch_slot(&owner);
                let ticket = slot.post_seek(SeekFrom::Start(start as u64)).unwrap();
                slot.dispatch_one(ticket).unwrap();
                let receipt = slot.receive(ticket).unwrap();
                assert_eq!(receipt.completion, FileCompletion::Sought(WorkerReply { value: Some(start as u64), status: success }));
                assert!(receipt.output.is_none());
                let ticket = slot.post_seek(SeekFrom::End(1)).unwrap();
                slot.dispatch_one(ticket).unwrap();
                assert_eq!(slot.receive(ticket).unwrap().completion,
                    FileCompletion::Sought(WorkerReply { value: None, status: Ok(translate(FileStatus(FileError::InvalidSeek.status()))) }));
                drop(slot);
                let mut window = [0xa5; 777];
                let count = window.len().min(frame.bytes.len() - start);
                file.read(&mut window, |reply| assert_eq!(reply, FileCompletion::Read(WorkerReply { value: count as u32, status: success })));
                assert_eq!(&window[..count], &frame.bytes[start..start + count]);
                assert!(window[count..].iter().all(|&byte| byte == 0xa5));
                file.seek(SeekFrom::Current(-1), |reply| assert_eq!(reply,
                    FileCompletion::Sought(WorkerReply { value: Some((start + count - 1) as u64), status: success })));
                let mut one = [0xa5; 1];
                file.read(&mut one, |reply| assert_eq!(reply, FileCompletion::Read(WorkerReply { value: 1, status: success })));
                assert_eq!(one[0], frame.bytes[start + count - 1]);
                let mut slot = file.dispatch_slot(&owner);
                assert_eq!(activity.get()[1..], baseline[1..]);
                let ticket = slot.post_close().unwrap();
                slot.dispatch_one(ticket).unwrap();
                assert_eq!(slot.receive(ticket).unwrap().completion, FileCompletion::Closed(WorkerReply { value: 0, status: success }));
                let ticket = slot.post_read(&mut retired).unwrap();
                slot.dispatch_one(ticket).unwrap();
                let receipt = slot.receive(ticket).unwrap();
                assert_eq!(receipt.completion, FileCompletion::Read(WorkerReply { value: 0, status: Ok(translate(FileStatus(FileError::InvalidHandle.status()))) }));
                assert_eq!(receipt.output.unwrap(), [0xa5]);
            }
            // Discarding an unreceived read does not undo cursor advancement.
            let mut abandoned = [0xa5; 17];
            let lost_ticket = {
                let mut slot = file.dispatch_slot(&owner);
                let ticket = slot.post_open_read().unwrap();
                slot.dispatch_one(ticket).unwrap();
                assert_eq!(slot.receive(ticket).unwrap().completion, FileCompletion::Opened(WorkerReply { value: (), status: success }));
                let ticket = slot.post_read(&mut abandoned).unwrap();
                slot.dispatch_one(ticket).unwrap();
                let dispatched = activity.get();
                drop(slot);
                assert_eq!(activity.get(), dispatched);
                ticket
            };
            assert_eq!(abandoned, frame.bytes[..17]);
            let mut continued = [0xa5; 17];
            let mut slot = file.dispatch_slot(&owner);
            let ticket = slot.post_read(&mut continued).unwrap();
            assert_eq!(slot.receive(lost_ticket).unwrap_err(), DispatchError::WrongOperation);
            slot.dispatch_one(ticket).unwrap();
            let receipt = slot.receive(ticket).unwrap();
            assert_eq!(receipt.completion, FileCompletion::Read(WorkerReply { value: 17, status: success }));
            assert_eq!(receipt.output.unwrap(), &frame.bytes[17..34]);
            // Remaining clean selected reader is abandoned only by the service.
        }
        assert_eq!(play.current().unwrap(), Some(changed_entry));
    }
    assert_eq!(worker.stat(other).unwrap(), other_stat);
    let (catalog, files) = worker.file_context();
    let mut continued = [0; 17];
    assert_eq!(files.read(catalog.io(), other, &mut continued), Ok(17));
    assert_eq!(continued, other_frame.bytes[17..34]);
    assert_eq!(files.close(catalog.io(), other).unwrap().status, 0);
    assert_eq!(catalog.resolve(target).unwrap(), changed_entry);
    println!("posted selected read: {} exact guarded bytes, same returned buffers, busy/pre-cancel untouched, wrong receipts retained, EOF and retired close, discarded read advanced once, unrelated reader intact", frame.bytes.len());
    println!("normal-reader seek: cancelled request no I/O; valid reverse/relative offsets, invalid end offset preserved cursor, exact selected bytes and no writes");
}

fn exercise(image: &mut [u8], layout: Layout, frames: &[Frame], target: &MediaPath, protect: bool) {
    let drive = Drive::parse(b'A').unwrap();
    let directory = MediaPath::parse("A:/DCIM/100_FUJI").unwrap();
    let selected_name = {
        let mut volume = HostVolume::adopt(image, 512).unwrap();
        Catalog::new(&mut volume, layout, drive).unwrap().resolve(target).unwrap().name
    };
    let selected_index = frames.iter().position(|frame| frame.name == selected_name).unwrap();
    {
        let mut volume = HostVolume::adopt(image, 512).unwrap();
        let mut catalog = Catalog::new(&mut volume, layout, drive).unwrap();
        let mut files = FileCpu::new(layout, None).unwrap();
        let mut browse = PlaybackBrowse::open(&mut catalog, directory, None).unwrap();
        for index in (0..frames.len()).rev() {
            read_frame(&browse, &mut catalog, &mut files, &frames[index], index == selected_index && !protect);
            if index != 0 { browse.step(&mut catalog, Direction::Previous).unwrap().unwrap(); }
        }
        assert_eq!(browse.step(&mut catalog, Direction::Previous).unwrap(), None);
        for index in 1..frames.len() {
            browse.step(&mut catalog, Direction::Next).unwrap().unwrap();
            read_frame(&browse, &mut catalog, &mut files, &frames[index], index == selected_index && !protect);
        }
        assert_eq!(browse.step(&mut catalog, Direction::Next).unwrap(), None);
        let selected = browse.select(&mut catalog, &frames[selected_index].name).unwrap();
        assert_eq!(selected.attributes.protected(), !protect);
        read_frame(&browse, &mut catalog, &mut files, &frames[selected_index], !protect);
    }
    typed_requests(image, layout, frames, None);
    posted_requests(image, layout, &frames[selected_index], &frames[(selected_index + 1) % frames.len()], target, protect);
    assert_eq!(mounted_layout(image), layout);
    let mut volume = HostVolume::adopt(image, 512).unwrap();
    let mut catalog = Catalog::new(&mut volume, layout, drive).unwrap();
    let mut files = FileCpu::new(layout, None).unwrap();
    let browse = PlaybackBrowse::open(&mut catalog, directory, Some(&frames[selected_index].name)).unwrap();
    read_frame(&browse, &mut catalog, &mut files, &frames[selected_index], protect);
}

fn save(image: &mut [u8], layout: Layout, frames: &[Frame]) {
    let drive = Drive::parse(b'A').unwrap();
    let directory = MediaPath::parse("A:/DCIM/100_FUJI").unwrap();
    let mut volume = HostVolume::adopt(image, layout.sector_bytes).unwrap();
    let mut catalog = Catalog::new(&mut volume, layout, drive).unwrap();
    assert!(catalog.resolve(&directory).unwrap().attributes.directory());
    let mut files = FileCpu::new(layout, catalog.allocation_bitmap().unwrap()).unwrap();
    let mut previous = None;
    for frame in frames {
        let path = directory.join(&frame.name).unwrap();
        assert_eq!(catalog.resolve(&path), Err(CatalogError::NotFound));
        let entry = catalog.create(&directory, frame.name, CreateKind::File).unwrap();
        assert_eq!(entry.size.0, 0);
        let handle = files.open(catalog.io(), entry, OpenMode::Write).unwrap();
        if let Some(old) = previous {
            assert_ne!(old, handle);
            assert_eq!(files.stat(old), Err(FileError::InvalidHandle));
        }
        let mut written = 0;
        // Deliberately cross sector/cluster boundaries within and between writes.
        for (index, chunk) in frame.bytes.chunks(777).enumerate() {
            assert_eq!(files.write(catalog.io(), handle, chunk),
                WriteOutcome { bytes: chunk.len(), error: None });
            written += chunk.len();
            let stat = files.stat(handle).unwrap();
            assert_eq!((stat.bytes, stat.position, stat.mode),
                (written as u64, written as u64, OpenMode::Write));
            if index == 0 {
                files.flush(catalog.io(), handle).unwrap();
                assert_eq!(catalog.resolve(&path).unwrap().size.0, written as u64);
            }
        }
        // Close must publish the data written after the explicit flush.
        assert_eq!(files.close(catalog.io(), handle).unwrap(), CloseCompletion { handle, status: 0 });
        assert_eq!(files.stat(handle), Err(FileError::InvalidHandle));
        assert_eq!(files.flush(catalog.io(), handle), Err(FileError::InvalidHandle));
        assert_eq!(files.write(catalog.io(), handle, b"x"),
            WriteOutcome { bytes: 0, error: Some(FileError::InvalidHandle) });
        let stored = catalog.resolve(&path).unwrap();
        assert_eq!(stored.name, frame.name);
        assert_eq!(stored.attributes.raw(), 0x20);
        assert_eq!(stored.size.0, frame.bytes.len() as u64);
        previous = Some(handle);
    }
}

fn save_sessions(image: &mut [u8], layout: Layout, frames: &[Frame], operation: &str) {
    let drive = Drive::parse(b'A').unwrap();
    let mut volume = HostVolume::adopt(image, layout.sector_bytes).unwrap();
    let catalog = Catalog::new(&mut volume, layout, drive).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let interrupted = operation == "save-interrupted";
    let mode = if operation == "save-renew" { FrameNumber::Renew } else { FrameNumber::Continuous };
    let persisted = if matches!(operation, "save-ahead" | "save-renew") {
        NumberPair { directory: 100, file: 7 }
    } else {
        NumberPair { directory: 0, file: 0 }
    };
    let mut profile = Profile::new(persisted);
    let mut selected_paths = Vec::new();
    {
        let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, mode);
        for frame in frames {
            selected_paths.push(save_one(&mut owner, &frame.bytes, interrupted));
        }
    }
    assert_eq!(profile.reads, if mode == FrameNumber::Continuous { frames.len() } else { 0 });
    assert_eq!(profile.resets, 0);
    let expected_pairs: Vec<_> = selected_paths.iter().map(|selected| selected.pair()).collect();
    assert_eq!(profile.writes, expected_pairs);
    assert_eq!(profile.pair, *expected_pairs.last().unwrap());
    let first = match operation {
        "save-ahead" => NumberPair { directory: 100, file: 8 },
        "save-rollover" => NumberPair { directory: 104, file: 4001 },
        _ => NumberPair { directory: 100, file: 4 },
    };
    assert_eq!(expected_pairs, [first, NumberPair { directory: first.directory, file: first.file + 1 }]);
    for (frame, selected) in frames.iter().zip(&selected_paths) {
        let path = MediaPath::parse(selected.as_str()).unwrap();
        if interrupted {
            assert_eq!(worker.catalog().resolve(&path), Err(CatalogError::NotFound));
        } else {
            let stored = worker.catalog().resolve(&path).unwrap();
            assert_eq!(stored.size.0, frame.bytes.len() as u64);
        }
    }
}

fn numbering_controls(image: &mut [u8], layout: Layout, operation: &str) {
    let drive = Drive::parse(b'A').unwrap();
    let mut volume = HostVolume::adopt(image, layout.sector_bytes).unwrap();
    let catalog = Catalog::new(&mut volume, layout, drive).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let mut profile = Profile::new(NumberPair { directory: 100, file: 7 });
    match operation {
        "numbering-ambiguous" | "numbering-limit" => {
            let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, FrameNumber::Continuous);
            let error = if operation == "numbering-ambiguous" { NumberingError::AmbiguousInventory }
                else { NumberingError::Decision(xm1_dcf_numbering::numbering::Status::FolderLimit) };
            assert_eq!(owner.select(), Err(error));
            assert!(profile.writes.is_empty());
        }
        "numbering-mode" => {
            let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, FrameNumber::Renew);
            owner.apply_mode(FrameNumber::Continuous).unwrap();
            owner.apply_mode(FrameNumber::Renew).unwrap();
            assert_eq!(owner.select().unwrap().pair(), NumberPair { directory: 100, file: 4 });
            assert_eq!(profile.writes, [NumberPair { directory: 100, file: 3 }]);
            assert_eq!(profile.resets, 1);
            assert_eq!(profile.reads, 0);
        }
        "numbering-occupied" => {
            let path = MediaPath::parse("A:/DCIM/100_FUJI/DSCF0003.JPG").unwrap();
            let original = worker.catalog().resolve(&path).unwrap();
            let reply = worker.create_exclusive(&path);
            assert_eq!(reply.status, Err(CatalogError::AlreadyExists));
            assert!(reply.value.is_none());
            assert_eq!(worker.catalog().resolve(&path).unwrap(), original);
        }
        _ => unreachable!(),
    }
}

struct FailingVolume<'a> {
    medium: HostVolume<'a>,
    first_data: &'a [u8],
    fail_write: Option<&'a [u8]>,
    seen_first: bool,
    fail_flush: bool,
    refused: bool,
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

fn save_failure(image: &mut [u8], layout: Layout, frame: &Frame, fail_flush: bool) {
    let drive = Drive::parse(b'A').unwrap();
    let persisted = NumberPair { directory: 100, file: 3 };
    let bytes = usize::from(layout.sector_bytes);
    let mut volume = FailingVolume {
        medium: HostVolume::adopt(image, layout.sector_bytes).unwrap(),
        first_data: &frame.bytes[..bytes],
        fail_write: (!fail_flush).then_some(&frame.bytes[bytes..2 * bytes]),
        seen_first: false, fail_flush, refused: false,
    };
    let catalog = Catalog::new(&mut volume, layout, drive).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let buffers: Vec<_> = frame.bytes.chunks(1536).collect();
    let mut profile = Profile::new(persisted);
    let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, FrameNumber::Continuous);
    let selected = owner.select().unwrap();
    assert_eq!(selected.pair(), NumberPair { directory: 100, file: 4 });
    let mut context = PreparedFrame::new(true);
    let mut reports = Vec::new();
    let (session, result) = owner.save_prepared(&selected, &buffers, &mut context,
        |report| reports.push(report), SaveRequest::Primary, DescriptorBank::BANK0,
        StorageVariant::Direct, RawStatus(2)).unwrap();
    assert!(context.completed.is_none() && context.one.is_none() && context.two.is_none());
    assert!(session.saved_path().is_none() && !session.cancel_finished());
    assert!(reports.is_empty());
    if fail_flush {
        assert_eq!(result, Ok(2));
        assert_eq!(session.result(), Some(-3));
        assert!(session.handle().is_none() && !session.registered() && context.advanced);
    } else {
        assert_eq!(result, Err(SessionError::Machine(SaveSessionError::Worker(SectorSaveError::ReleaseUnavailable))));
        assert!(matches!(session.last_completion(), Some(WorkerCompletion::Written(reply)) if reply.status != 0 && reply.value == bytes as u32));
        assert!(session.result().is_none() && session.registered() && !context.advanced);
        assert_eq!(owner.select(), Err(NumberingError::OutstandingSave));
    }
    drop(owner);
    assert_eq!(profile.pair, persisted);
    assert!(profile.writes.is_empty());
    if !fail_flush {
        assert_eq!(worker.stat(session.handle().unwrap()).unwrap().position, bytes as u64);
    }
    let catalog = worker.catalog();
    assert!(catalog.io().refused);
    assert_eq!(session.resolved_path(), Some("A:/DCIM/100_FUJI/DSCF0004.JPG"));
    assert!(catalog.resolve(&MediaPath::parse(session.resolved_path().unwrap()).unwrap()).is_ok());
}

fn verify_saves(image: &mut [u8], layout: Layout, frames: &[Frame]) {
    let drive = Drive::parse(b'A').unwrap();
    let directory = MediaPath::parse("A:/DCIM/100_FUJI").unwrap();
    let mut volume = HostVolume::adopt(image, layout.sector_bytes).unwrap();
    let mut catalog = Catalog::new(&mut volume, layout, drive).unwrap();
    let mut files = FileCpu::new(layout, catalog.allocation_bitmap().unwrap()).unwrap();
    for frame in frames {
        let browse = PlaybackBrowse::open(&mut catalog, directory, Some(&frame.name)).unwrap();
        read_frame(&browse, &mut catalog, &mut files, frame, false);
    }
}

fn verify_recorded_exif(image: &mut [u8], layout: Layout, frames: &[Frame]) {
    assert_eq!(frames.len(), 2);
    let drive = Drive::parse(b'A').unwrap();
    let directory = MediaPath::parse("A:/DCIM/100_FUJI").unwrap();
    let mut volume = HostVolume::adopt(image, layout.sector_bytes).unwrap();
    let mut catalog = Catalog::new(&mut volume, layout, drive).unwrap();
    let mut files = FileCpu::new(layout, catalog.allocation_bitmap().unwrap()).unwrap();
    let mut browse = PlaybackBrowse::open(&mut catalog, directory, Some(&frames[0].name)).unwrap();
    fn date_text(date: &Option<ExifDate>) -> &str { date.as_ref().map(ExifDate::as_str).unwrap_or("-") }
    fn rational_text(value: Option<ExifRational>) -> String {
        value.map_or_else(|| "-".into(), |r| format!("{}/{}", r.numerator, r.denominator))
    }
    for (index, direction) in [(0, None), (1, Some(Direction::Next)), (0, Some(Direction::Previous))] {
        if let Some(direction) = direction { browse.step(&mut catalog, direction).unwrap().unwrap(); }
        let entry = browse.current(&mut catalog).unwrap().unwrap();
        let (dates, exposure) = read_frame(&browse, &mut catalog, &mut files, &frames[index], false);
        for date in [dates.modified, dates.original, dates.digitized].into_iter().flatten() {
            assert_ne!(&date.as_str().as_bytes()[..4], &entry.created.digits()[..4]);
            assert_ne!(&date.as_str().as_bytes()[..4], &entry.modified.digits()[..4]);
        }
        println!("EXIF dates {}: {} | {} | {}", index + 1,
            date_text(&dates.modified), date_text(&dates.original), date_text(&dates.digitized));
        println!("EXIF exposure {}: {} | {} | {}", index + 1,
            rational_text(exposure.exposure_time), rational_text(exposure.f_number),
            exposure.iso.map_or_else(|| "-".into(), |iso| iso.to_string()));
    }
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert!(args.len() >= 3);
    let mut image = regular_file(&args[1]);
    if args[0].starts_with("profile-") {
        assert_eq!(args.len(), 6);
        profile_fixture::exercise(&args[0], &mut image, &args[3], &args[4], &regular_file(&args[5]));
        OpenOptions::new().write(true).create_new(true).open(&args[2]).unwrap().write_all(&image).unwrap();
        return;
    }
    let has_selection = matches!(args[0].as_str(), "protect" | "unprotect" | "cancel-protection-request");
    let capture = args[0].starts_with("capture-");
    let first_frame = if has_selection || capture { 4 } else { 3 };
    assert!(args.len() >= first_frame);
    assert_eq!((args.len() - first_frame) % 3, 0);
    let selection = has_selection.then(|| MediaPath::parse(&args[3]).unwrap());
    let layout = mounted_layout(&mut image);
    if args[0] == "geometry" {
        println!("{} {} {} {} {} {}", layout.fat_start.0, layout.root.0, layout.data_start.0,
            layout.cluster_sectors, layout.clusters + 2, layout.root_entries);
        return;
    }
    let frames: Vec<_> = args[first_frame..].chunks_exact(3).map(|fields| {
        let name = EntryName::parse(Path::new(&fields[0]).file_name().unwrap().to_str().unwrap()).unwrap();
        let bytes = regular_file(&fields[0]);
        assert!(bytes.len() > usize::from(layout.cluster_sectors) * usize::from(layout.sector_bytes));
        let capture_rgb = capture.then(|| regular_file(&format!("{}.rgb", fields[0])));
        Frame { name, dimensions: (number(&fields[1]), number(&fields[2])), bytes, capture_rgb }
    }).collect();
    match args[0].as_str() {
        "protect" | "unprotect" => {
            assert!(frames.len() >= 3);
            let protect = args[0] == "protect";
            exercise(&mut image, layout, &frames, selection.as_ref().unwrap(), protect);
            println!("{}: selected frame read-only={}, {} complete JPEG streams and catalog reopen checked", args[0], protect, frames.len());
        }
        "play-requests" | "cancel-protection-request" => {
            assert!(frames.len() >= 3);
            typed_requests(&mut image, layout, &frames, selection.as_ref());
            println!("{}: typed selection, open/read/close and completion checked for {} complete JPEG streams", args[0], frames.len());
        }
        "save" => {
            assert!(frames.len() >= 2);
            save(&mut image, layout, &frames);
            println!("saved {} consecutive JPEGs with explicit flush, dirty close and retired write handles", frames.len());
        }
        "save-session" | "save-interrupted" | "save-ahead" | "save-renew" | "save-rollover" => {
            assert_eq!(frames.len(), 2);
            save_sessions(&mut image, layout, &frames, &args[0]);
            println!("{}: {} numbered JPEG develop/save-facade sessions, actual worker completions", args[0], frames.len());
        }
        "capture-save" | "capture-interrupted" | "capture-controls" | "capture-short-write" | "capture-close-failed" => {
            assert_eq!(frames.len(), 2);
            capture_handoff_fixture::run(&mut image, layout, &frames, &args[0], &args[3]);
            if matches!(args[0].as_str(), "capture-short-write" | "capture-close-failed") { return; }
        }
        "save-refused" | "save-close-failed" => {
            save_failure(&mut image, layout, &frames[0], args[0] == "save-close-failed");
            println!("{}: no successful save, no deletion, task slots clear", args[0]);
            return;
        }
        "numbering-ambiguous" | "numbering-limit" | "numbering-mode" | "numbering-occupied" => {
            let before = image.clone();
            numbering_controls(&mut image, layout, &args[0]);
            assert_eq!(image, before);
            println!("{}: numbering control leaves the FAT image unchanged", args[0]);
            return;
        }
        "verify-saves" => {
            verify_saves(&mut image, layout, &frames);
            println!("reopened stored image and checked {} complete JPEG streams", frames.len());
            return;
        }
        "verify-recorded-exif" => {
            verify_recorded_exif(&mut image, layout, &frames);
            return;
        }
        _ => panic!("fixture operation"),
    }
    OpenOptions::new().write(true).create_new(true).open(&args[2]).unwrap().write_all(&image).unwrap();
}
