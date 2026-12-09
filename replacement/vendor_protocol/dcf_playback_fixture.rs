use std::cell::Cell;
use super::{Layout, regular_file, capture_handoff_fixture::settings};
use xm1_sector_save::{FrameNumber, frame_number_delivery::FrameNumberApplication};
use xm1_settings_storage_core::{BANK_WINDOW, PREVIOUS_WINDOW, mirror::{BackupKey, HEADER_BYTES}};
use xm1_vendor_protocol::{filesystem_catalog::{Catalog, CatalogError, Drive, EntryLocation, MediaPath},
    filesystem_file_cpu::OpenMode, filesystem_format::{FormatError, Sector, SectorCount},
    filesystem_mount::mount_fat16, filesystem_runtime::{HostVolume, SectorIo}, filesystem_worker::{FileCompletion, PlaybackDispatchOwner, SectorFileWorker, completion::{translate, RawStatus}},
    media_parser::MediaFormat, playback_browse::{BrowseError, DcfError, DcfObjectKey, Direction, MountedPhotoPlayback,
        ObjectProtection, PhotoSource, ProtectionOutcome}};

const PAIR_JPG: &str = "A:/DCIM/116_FUJI/DSCF6070.JPG";
const PAIR_RAF: &str = "A:/DCIM/116_FUJI/ALT_6070.RAF";
const PAIR_OPAQUE: &str = "A:/DCIM/116_FUJI/SND_6070.WAV";
const EXTENSIONLESS: &str = "A:/DCIM/116_FUJI/SND_6070";
const BACKUP: &str = "A:/DCIM/116_FUJI/SND_6070.BACKUP";
const RAW: &str = "A:/DCIM/116_FUJI/DSCF6069.RAF";
const SAME_NUMBER: &str = "A:/DCIM/100_MISC/DSCF6070.JPG";
const SAME_NUMBER_STORED: &str = "A:/DCIM/100_miSc/dScf6070.jpg";

fn key(directory: u16, file: u16) -> DcfObjectKey { DcfObjectKey::new(directory, file).unwrap() }
fn path(value: &str) -> MediaPath { MediaPath::parse(value).unwrap() }
fn selected<I: SectorIo>(play: &mut MountedPhotoPlayback<'_, '_, I>) -> DcfObjectKey { play.current().unwrap().unwrap().key }
fn previous<I: SectorIo>(play: &mut MountedPhotoPlayback<'_, '_, I>, expected: DcfObjectKey) {
    assert_eq!(play.step(Direction::Previous).unwrap().unwrap().key, expected);
}
fn next<I: SectorIo>(play: &mut MountedPhotoPlayback<'_, '_, I>, expected: DcfObjectKey) {
    assert_eq!(play.step(Direction::Next).unwrap().unwrap().key, expected);
}
fn consume<I: SectorIo>(play: &mut MountedPhotoPlayback<'_, '_, I>, issuer: &PlaybackDispatchOwner, member: &str,
    expected: &[u8], format: MediaFormat, dimensions: (u32, u32)) {
    let member = path(member);
    let mut buffer = [0xa5; 793];
    let scratch = &mut buffer[7..784];
    let ptr = scratch.as_ptr();
    let mut at = 0;
    let result = play.consume_member(&member, issuer, PhotoSource::Full, scratch, |_| true, |bytes| {
        assert_eq!(bytes.as_ptr(), ptr);
        assert_eq!(bytes, &expected[at..at + bytes.len()]);
        at += bytes.len();
    }).unwrap();
    assert_eq!((result.bytes as usize, at), (expected.len(), expected.len()));
    assert_eq!((result.information.format, result.information.image_width, result.information.image_height), (format, dimensions.0, dimensions.1));
    assert_eq!(&buffer[..7], &[0xa5; 7]);
    assert_eq!(&buffer[784..], &[0xa5; 9]);
}

#[derive(Clone, Copy)]
enum Fault { None, WriteAt(EntryLocation), FlushAfter(u32), ReadAfterFirstFlush { persistent: bool } }
struct Volume<'a, 'probe> {
    inner: HostVolume<'a>, activity: &'probe Cell<[u32; 3]>, fault: Fault,
    wrote: bool, armed: bool, refused: bool,
}
impl SectorIo for Volume<'_, '_> {
    fn sector_bytes(&self) -> u16 { self.inner.sector_bytes() }
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        self.activity.update(|[r,w,f]| [r+1,w,f]);
        if self.armed {
            let Fault::ReadAfterFirstFlush { persistent } = self.fault else { unreachable!() };
            self.armed = persistent;
            self.refused = true;
            return Err(FormatError::Device(3));
        }
        self.inner.read(sector, output)
    }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        self.activity.update(|[r,w,f]| [r,w+1,f]);
        if let Fault::WriteAt(location) = self.fault {
            if sector == location.sector && bytes[usize::from(location.offset) + 11] & 1 != 0 {
                self.refused = true;
                return Err(FormatError::Write);
            }
        }
        self.inner.write(sector, bytes)?;
        self.wrote = true;
        Ok(())
    }
    fn flush(&mut self) -> Result<(), FormatError> {
        self.activity.update(|[r,w,f]| [r,w,f+1]);
        if matches!(self.fault, Fault::FlushAfter(count) if self.activity.get()[1] == count) && !self.refused {
            self.refused = true;
            return Err(FormatError::Flush);
        }
        self.inner.flush()?;
        if self.wrote && matches!(self.fault, Fault::ReadAfterFirstFlush { .. }) && !self.refused { self.armed = true; }
        Ok(())
    }
}

fn pair<I: SectorIo>(application: &mut FrameNumberApplication<'_, '_, I>, issuer: &PlaybackDispatchOwner,
    images: &[Vec<u8>; 4], activity: &Cell<[u32; 3]>, protected: bool) {
    let mut play = application.photo_playback().unwrap();
    assert_eq!(selected(&mut play), key(116, 6071));
    assert_eq!(play.step(Direction::Next).unwrap(), None);
    previous(&mut play, key(116, 6070));
    let object = play.current().unwrap().unwrap();
    assert_eq!((object.members, object.readable_members, object.protection), (4, 2,
        if protected { ObjectProtection::Writable } else { ObjectProtection::ReadOnly }));
    let mut membership = Vec::new();
    play.visit_members(|path, entry, format| membership.push((path, entry.attributes.readonly(), format))).unwrap();
    assert_eq!(membership, [(path(PAIR_JPG), !protected, Some(MediaFormat::Jpeg)),
        (path(PAIR_OPAQUE), !protected, None), (path(PAIR_RAF), !protected, Some(MediaFormat::Raf)),
        (path(EXTENSIONLESS), !protected, None)]);
    consume(&mut play, issuer, PAIR_JPG, &images[0], MediaFormat::Jpeg, (320, 240));
    consume(&mut play, issuer, PAIR_RAF, &images[1], MediaFormat::Raf, (352, 256));
    for invalid in [PAIR_OPAQUE, EXTENSIONLESS, BACKUP, SAME_NUMBER, RAW, "B:/DCIM/116_FUJI/DSCF6070.JPG",
        "A:/DCIM/116_FUJI/BAD-6070.JPG", "A:/DCIM/116_FUJI/DSCF0000.JPG"] {
        assert_eq!(play.consume_member(&path(invalid), issuer, PhotoSource::Full, &mut [0; 64],
            |_| panic!("nonmember or opaque path cannot open"), |_| panic!("nonmember cannot stream")), Err(BrowseError::Dcf(DcfError::NotPhotoMember)));
    }
    let before = activity.get();
    assert_eq!(play.protect_current(protected, true), Ok(ProtectionOutcome::Cancelled));
    assert_eq!(activity.get(), before);
    let target = if protected { ObjectProtection::ReadOnly } else { ObjectProtection::Writable };
    assert_eq!(play.protect_current(protected, false), Ok(ProtectionOutcome::Complete { confirmed: 4, protection: target }));
    assert_eq!(play.current().unwrap().unwrap().protection, target);
    previous(&mut play, key(116, 6069));
    consume(&mut play, issuer, RAW, &images[2], MediaFormat::Raf, (384, 288));
    assert_eq!(play.protect_current(protected, false), Ok(ProtectionOutcome::Complete { confirmed: 1, protection: target }));
    assert_eq!(play.current().unwrap().unwrap().protection, target);
    drop(play);

    let mut play = application.photo_playback().unwrap();
    assert_eq!(selected(&mut play), key(116, 6069));
    println!("DCF no-shot PLAY re-entry retained 116-6069; paired 116-6070 was one visit, exact JPG/alternate RAF reads and WAV/extensionless opaque member attrs; protection={target:?}");
    for expected in [key(116,6068), key(116,6067), key(100,6070), key(100,2), key(100,1)] {
        previous(&mut play, expected);
        if expected == key(100,6070) {
            assert_eq!(play.current().unwrap().unwrap().directory, path("A:/DCIM/100_miSc"));
            let requested = path(SAME_NUMBER);
            let file = play.selected_file(&requested, |completion| assert!(matches!(completion,
                FileCompletion::Selected(reply) if reply.status == Ok(translate(RawStatus(0)))))).unwrap();
            assert_eq!(file.selected_path(), Some(&path(SAME_NUMBER_STORED)));
            drop(file);
            consume(&mut play, issuer, SAME_NUMBER, &images[3], MediaFormat::Jpeg, (384, 288));
            println!("DCF case-equivalent full path read retained actual 100_miSc/dScf6070.jpg; same-number other directory remains distinct");
        }
    }
    assert_eq!(play.step(Direction::Previous).unwrap(), None);
    assert_eq!(selected(&mut play), key(100,1));
    for expected in [key(100,2), key(100,6070), key(116,6067), key(116,6068), key(116,6069), key(116,6070), key(116,6071)] { next(&mut play, expected); }
    assert_eq!(play.step(Direction::Next).unwrap(), None);
    assert_eq!(selected(&mut play), key(116,6071));
    println!("DCF numeric visits: LEFT 116-6071,6070,6069,6068,6067,100-6070,0002,0001; RIGHT exact reverse; no wrap, nonimage-only/non-DCF skipped");
}

pub(super) fn run(operation: &str, image: &mut [u8], layout: Layout, inputs: &[String]) {
    let drive = Drive::parse(b'A').unwrap();
    let backing = SectorCount(u32::try_from(image.len() / 512).unwrap());
    let fault = match operation {
        "dcf-partial" => {
            let mut volume = HostVolume::adopt(image, layout.sector_bytes).unwrap();
            let mut catalog = Catalog::new(&mut volume, layout, drive).unwrap();
            Fault::WriteAt(catalog.resolve(&path(PAIR_OPAQUE)).unwrap().location)
        }
        "dcf-traversal" => Fault::ReadAfterFirstFlush { persistent: false },
        "dcf-unknown" => Fault::ReadAfterFirstFlush { persistent: true },
        "dcf-flush" => Fault::FlushAfter(2),
        _ => Fault::None,
    };
    let mut live = settings::backing_bytes(None);
    let mut shadow = live[..HEADER_BYTES].try_into().unwrap();
    let keys = core::array::from_fn(|index| BackupKey(index as u16));
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous_window = [0x5a; PREVIOUS_WINDOW];
    let storage = settings::open(&mut live, &mut shadow, &keys, &mut banks, &mut previous_window);
    settings::frame_mode(&storage, FrameNumber::Continuous);
    let activity = Cell::new([0; 3]);
    let mut volume = Volume { inner: HostVolume::adopt(image, layout.sector_bytes).unwrap(), activity: &activity,
        fault, wrote: false, armed: false, refused: false };
    let catalog = mount_fat16(&mut volume, backing, drive).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let writer = (operation == "dcf-writer").then(|| worker.open(PAIR_RAF, OpenMode::Append).value.unwrap());
    let mut application = settings::frame_application(&mut worker, &storage);
    let issuer = PlaybackDispatchOwner::new();
    match operation {
        "dcf-protect" | "dcf-unprotect" => {
            let images: [Vec<u8>; 4] = core::array::from_fn(|index| regular_file(&inputs[index]));
            pair(&mut application, &issuer, &images, &activity, operation == "dcf-protect");
        }
        "dcf-ambiguous-directory" => {
            assert!(matches!(application.photo_playback(), Err(DcfError::AmbiguousDirectory(116))));
            assert_eq!(activity.get()[1..], [0, 0]);
        }
        "dcf-ambiguous-object" | "dcf-jpg-thm" | "dcf-double-thm" => {
            let mut play = application.photo_playback().unwrap();
            let (invalid, prior) = if operation == "dcf-double-thm" {
                previous(&mut play, key(116,6070));
                (key(116,6069), key(116,6070))
            } else { (key(116,6070), key(116,6071)) };
            assert_eq!(play.step(Direction::Previous), Err(DcfError::AmbiguousObject(invalid)));
            assert_eq!(selected(&mut play), prior);
            assert_eq!(activity.get()[1..], [0, 0]);
            println!("DCF object composition refused {operation} with zero member writes/flushes; prior selection retained");
        }
        "dcf-writer" => {
            let mut play = application.photo_playback().unwrap();
            previous(&mut play, key(116,6070));
            let before = activity.get();
            assert_eq!(play.protect_current(true, false), Err(DcfError::Catalog(CatalogError::FileInUse)));
            assert_eq!(activity.get()[1..], before[1..]);
            assert_eq!(play.current().unwrap().unwrap().protection, ObjectProtection::Writable);
            println!("DCF grouped preflight: active writer on later alternate-prefix RAF refused before any member write/flush");
        }
        "dcf-partial" | "dcf-flush" | "dcf-traversal" | "dcf-unknown" => {
            let mut play = application.photo_playback().unwrap();
            previous(&mut play, key(116,6070));
            let expected_error = match operation { "dcf-partial" => FormatError::Write, "dcf-flush" => FormatError::Flush, _ => FormatError::Device(3) };
            let expected_member = matches!(operation, "dcf-partial" | "dcf-flush").then(|| path(PAIR_OPAQUE));
            let current = if operation == "dcf-unknown" { Err(DcfError::Catalog(CatalogError::Io(FormatError::Device(3)))) }
                else { Ok(ObjectProtection::Mixed) };
            assert_eq!(play.protect_current(true, false), Ok(ProtectionOutcome::Partial {
                confirmed: 1, failed: expected_member, error: CatalogError::Io(expected_error), current }));
            if operation != "dcf-unknown" {
                assert_eq!(play.current().unwrap().unwrap().protection, ObjectProtection::Mixed);
                drop(play);
                let mut play = application.photo_playback().unwrap();
                assert_eq!(play.current().unwrap().unwrap().protection, ObjectProtection::Mixed);
            }
            println!("DCF grouped partial: one confirmed member, failed path={}, error={expected_error:?}, fresh state={current:?}; no invented rollback",
                if expected_member.is_some() { PAIR_OPAQUE } else { "none (scan)" });
        }
        _ => panic!("DCF fixture operation"),
    }
    drop(application);
    if let Some(writer) = writer { assert_eq!(worker.close(writer).status, Ok(translate(RawStatus(0)))); }
    if matches!(operation, "dcf-partial" | "dcf-flush" | "dcf-traversal" | "dcf-unknown") { assert!(worker.catalog().io().refused); }
    if matches!(operation, "dcf-ambiguous-object" | "dcf-jpg-thm" | "dcf-double-thm") {
        let invalid = key(116, if operation == "dcf-double-thm" {6069} else {6070});
        let mut selected = Some(invalid);
        assert!(matches!(MountedPhotoPlayback::open(&mut worker, &mut selected), Err(DcfError::AmbiguousObject(key)) if key == invalid));
        assert_eq!(selected, Some(invalid));
    }
    if operation == "dcf-writer" {
        let mut selected = Some(key(116,9999));
        assert!(matches!(MountedPhotoPlayback::open(&mut worker, &mut selected), Err(DcfError::Catalog(CatalogError::NotFound))));
        assert_eq!(selected, Some(key(116,9999)));
    }
}
