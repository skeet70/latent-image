//! Host-only verification of ordinary files on independently populated FAT16 media.
use std::{fs, io::Write, path::Path};
use xm1_vendor_protocol::filesystem_catalog::{Catalog, CatalogError, Drive, EntryName, MediaPath};
use xm1_vendor_protocol::filesystem_file_cpu::{FileCpu, FileError, FileHandle};
use xm1_vendor_protocol::filesystem_format::SectorCount;
use xm1_vendor_protocol::filesystem_mount::mount_fat16;
use xm1_vendor_protocol::filesystem_runtime::HostVolume;
use xm1_vendor_protocol::filesystem_worker::{PlaybackDispatchOwner, SectorFileWorker};
use xm1_vendor_protocol::media_parser::{MediaError, MediaFormat, ThumbRange};
use xm1_vendor_protocol::playback_browse::{consume_photo_path, BrowseError, DcfObjectKey, Direction, MediaReader, MountedPhotoPlayback, PhotoSource, PlaybackBrowse, SelectedPhoto};

const RAF_OFFSET: u32 = 525;
const JPG: &str = "DSCF0002.JPG";
const RAF: &str = "DSCF0002.RAF";
const DIRECTORY: &str = "A:/DCIM/100_FUJI";

fn regular_file(path: &Path) -> Vec<u8> {
    assert!(fs::metadata(path).unwrap().is_file(), "fixture must be a regular file");
    fs::read(path).unwrap()
}

fn name(value: &str) -> EntryName { EntryName::parse(value).unwrap() }

fn read_exact(mut reader: MediaReader<'_, HostVolume<'_>>, expected: &[u8]) -> FileHandle {
    let mut at = 0;
    while at < expected.len() {
        let mut chunk = [0xa5; 777];
        let n = reader.read(&mut chunk).unwrap();
        assert_eq!(n, (expected.len() - at).min(chunk.len()));
        assert_eq!(&chunk[..n], &expected[at..at+n]);
        assert!(chunk[n..].iter().all(|&byte| byte == 0xa5));
        at += n;
    }
    assert_eq!(reader.read(&mut [0]), Err(FileError::EndOfFile));
    let closed = reader.close().unwrap();
    assert_eq!(closed.status, 0);
    closed.handle
}

fn source(photo: &mut SelectedPhoto<'_, HostVolume<'_>>, selected: PhotoSource, expected: &[u8]) -> FileHandle {
    read_exact(photo.open_source(selected).unwrap(), expected)
}

fn retired(files: &FileCpu, handles: &[FileHandle]) {
    for &handle in handles { assert_eq!(files.stat(handle), Err(FileError::InvalidHandle)); }
}

struct Inputs {
    jpg: Vec<u8>, raf: Vec<u8>, jpeg: Vec<u8>, thumbnail: Vec<u8>,
}
impl Inputs {
    fn load(root: &Path) -> Self {
        Self { jpg: regular_file(&root.join(JPG)), raf: regular_file(&root.join(RAF)),
            jpeg: regular_file(&root.join("embedded.jpg")), thumbnail: regular_file(&root.join("thumb.jpg")) }
    }
}

fn check_jpg(browse: &PlaybackBrowse, worker: &mut SectorFileWorker<'_, HostVolume<'_>>, inputs: &Inputs, protected: bool) {
    let (catalog, files) = worker.file_context();
    let mut photo = browse.inspect_current(catalog, files, &mut [0; 64]).unwrap();
    assert_eq!(photo.entry().name, name(JPG));
    assert_eq!(photo.entry().attributes.protected(), protected);
    assert_eq!(photo.information().format, MediaFormat::Jpeg);
    assert_eq!((photo.information().image_width, photo.information().image_height), (352, 256));
    assert!(matches!(photo.open_source(PhotoSource::Embedded), Err(BrowseError::EmbeddedUnavailable)));
    assert!(matches!(photo.open_source(PhotoSource::Preview), Err(BrowseError::PreviewUnavailable)));
    let full = source(&mut photo, PhotoSource::Full, &inputs.jpg);
    drop(photo);
    retired(files, &[full]);
}

fn check_raf(browse: &PlaybackBrowse, worker: &mut SectorFileWorker<'_, HostVolume<'_>>, inputs: &Inputs, protected: bool) {
    let (catalog, files) = worker.file_context();
    let mut photo = browse.inspect_current(catalog, files, &mut [0; 64]).unwrap();
    assert_eq!(photo.entry().name, name(RAF));
    assert_eq!(photo.entry().attributes.protected(), protected);
    let info = photo.information();
    assert_eq!(info.format, MediaFormat::Raf);
    assert_eq!((info.image_width, info.image_height), (416, 304));
    assert_eq!((info.secondary_width, info.secondary_height), (416, 304));
    assert_eq!((info.primary_width, info.primary_height), (96, 64));
    assert_eq!(info.embedded_image, Some(ThumbRange { offset: RAF_OFFSET, bytes: inputs.jpeg.len() as u32 }));
    assert_eq!(info.thumbnail, Some(ThumbRange { offset: RAF_OFFSET + 12 + 80, bytes: inputs.thumbnail.len() as u32 }));
    let full = source(&mut photo, PhotoSource::Full, &inputs.raf);
    let embedded = source(&mut photo, PhotoSource::Embedded, &inputs.jpeg);
    let preview = source(&mut photo, PhotoSource::Preview, &inputs.thumbnail);
    drop(photo);
    retired(files, &[full, embedded, preview]);
}

fn exercise_pair(worker: &mut SectorFileWorker<'_, HostVolume<'_>>, inputs: &Inputs, before: (bool, bool), after: (bool, bool)) {
    let dir = MediaPath::parse(DIRECTORY).unwrap();
    let mut browse = PlaybackBrowse::open(worker.catalog(), dir, None).unwrap();
    // Independently populated physical order: JPG, NOTE.TXT, RAF.
    check_raf(&browse, worker, inputs, before.1);
    assert_eq!(browse.step(worker.catalog(), Direction::Next).unwrap(), None);
    assert_eq!(browse.step(worker.catalog(), Direction::Previous).unwrap().unwrap().name, name(JPG));
    check_jpg(&browse, worker, inputs, before.0);
    assert_eq!(browse.step(worker.catalog(), Direction::Previous).unwrap(), None);
    assert_eq!(browse.select(worker.catalog(), &name("NOTE.TXT")), Err(CatalogError::NotFound));
    assert_eq!(browse.current(worker.catalog()).unwrap().unwrap().name, name(JPG));
    assert_eq!(browse.step(worker.catalog(), Direction::Next).unwrap().unwrap().name, name(RAF));
    assert_eq!(browse.select(worker.catalog(), &name("dscf0002.raf")).unwrap().name, name(RAF));
    if before.1 != after.1 {
        assert_eq!(browse.protect_current(worker, after.1).unwrap().attributes.protected(), after.1);
    }
    check_raf(&browse, worker, inputs, after.1);
    assert_eq!(browse.select(worker.catalog(), &name("dscf0002.jpg")).unwrap().name, name(JPG));
    if before.0 != after.0 {
        assert_eq!(browse.protect_current(worker, after.0).unwrap().attributes.protected(), after.0);
    }
    check_jpg(&browse, worker, inputs, after.0);
    let reopened = PlaybackBrowse::open(worker.catalog(), dir, Some(&name(RAF))).unwrap();
    check_raf(&reopened, worker, inputs, after.1);
}

fn consume_selected(play: &mut MountedPhotoPlayback<'_, '_, HostVolume<'_>>, path: &MediaPath, issuer: &PlaybackDispatchOwner,
    source: PhotoSource, expected: &[u8]) -> xm1_vendor_protocol::playback_browse::ConsumedPhoto {
    let mut scratch = [0xa5; 777];
    let ptr = scratch.as_ptr();
    let mut at = 0;
    let consumed = play.consume_member(path, issuer, source, &mut scratch, |_| true, |bytes| {
        assert_eq!(bytes.as_ptr(), ptr);
        assert_eq!(bytes, &expected[at..at + bytes.len()]);
        at += bytes.len();
    }).unwrap();
    assert_eq!((consumed.bytes as usize, at), (expected.len(), expected.len()));
    assert_eq!(play.current().unwrap().unwrap().key, DcfObjectKey::from_photo_path(path).unwrap());
    consumed
}

fn exercise_receipts(worker: &mut SectorFileWorker<'_, HostVolume<'_>>, inputs: &Inputs) {
    let issuer = PlaybackDispatchOwner::new();
    let directory = MediaPath::parse(DIRECTORY).unwrap();
    let raf_path = directory.join(&name(RAF)).unwrap();
    let jpg_path = directory.join(&name(JPG)).unwrap();
    let raf = worker.catalog().resolve(&raf_path).unwrap();
    let jpg = worker.catalog().resolve(&jpg_path).unwrap();
    let mut key = None;
    let mut play = MountedPhotoPlayback::open(worker, &mut key).unwrap();
    let object = play.current().unwrap().unwrap();
    assert_eq!(object.key, DcfObjectKey::new(100, 2).unwrap());
    assert_eq!((object.members, object.readable_members), (2, 2));
    for (source, bytes) in [(PhotoSource::Full, &inputs.raf), (PhotoSource::Embedded, &inputs.jpeg),
        (PhotoSource::Preview, &inputs.thumbnail)] {
        let consumed = consume_selected(&mut play, &raf_path, &issuer, source, bytes);
        assert_eq!(consumed.entry, raf);
        assert_eq!(consumed.information.format, MediaFormat::Raf);
        assert_eq!((consumed.information.image_width, consumed.information.image_height), (416, 304));
        assert_eq!((consumed.information.primary_width, consumed.information.primary_height), (96, 64));
        assert_eq!(consumed.information.thumbnail, Some(ThumbRange { offset: RAF_OFFSET + 12 + 80,
            bytes: inputs.thumbnail.len() as u32 }));
    }
    assert_eq!(play.step(Direction::Previous).unwrap(), None);
    assert_eq!(play.step(Direction::Next).unwrap(), None);
    let consumed = consume_selected(&mut play, &jpg_path, &issuer, PhotoSource::Full, &inputs.jpg);
    assert_eq!(consumed.entry, jpg);
    assert_eq!((consumed.information.image_width, consumed.information.image_height), (352, 256));
    assert_eq!(play.consume_member(&jpg_path, &issuer, PhotoSource::Preview, &mut [0; 64], |_| true,
        |_| panic!("unavailable JPG preview must not select its RAF sibling")), Err(BrowseError::PreviewUnavailable));
    assert_eq!(play.current().unwrap(), Some(object));
    consume_selected(&mut play, &raf_path, &issuer, PhotoSource::Preview, &inputs.thumbnail);
    drop(play);

    let directory = MediaPath::parse("A:/DCIM/101_FUJI").unwrap();
    let partial = directory.join(&name("PARTIAL.RAF")).unwrap();
    assert_eq!(consume_photo_path(worker, &partial, &issuer, PhotoSource::Embedded, &mut [0; 64], |_| true,
        |_| panic!("truncated embedded range cannot stream")), Err(BrowseError::Media(MediaError::Truncated)));
    let mut at = 0;
    let consumed = consume_photo_path(worker, &partial, &issuer, PhotoSource::Preview, &mut [0; 777], |_| true, |bytes| {
        assert_eq!(bytes, &inputs.thumbnail[at..at + bytes.len()]);
        at += bytes.len();
    }).unwrap();
    assert_eq!((consumed.bytes as usize, at), (inputs.thumbnail.len(), inputs.thumbnail.len()));
    let outside = directory.join(&name("OUTSIDE.RAF")).unwrap();
    assert_eq!(consume_photo_path(worker, &outside, &issuer, PhotoSource::Preview, &mut [0; 64], |_| true,
        |_| panic!("out-of-embedded preview cannot stream")), Err(BrowseError::Media(MediaError::Truncated)));
    let short = directory.join(&name("SHORT.RAF")).unwrap();
    assert_eq!(consume_photo_path(worker, &short, &issuer, PhotoSource::Full, &mut [0; 64], |_| true,
        |_| panic!("truncated header cannot stream")), Err(BrowseError::Media(MediaError::Truncated)));
    println!("receipt-driven mounted selection: one DCF object, explicit JPEG and RAF paths, exact original/embedded/preview bytes, refused unavailable and out-of-bounds sources");
}

fn exercise_controls(catalog: &mut Catalog<'_, HostVolume<'_>>, files: &mut FileCpu, root: &Path, inputs: &Inputs) {
    let dir = MediaPath::parse("A:/DCIM/101_FUJI").unwrap();
    let mut browse = PlaybackBrowse::open(catalog, dir, Some(&name("PARTIAL.RAF"))).unwrap();
    let mut photo = browse.inspect_current(catalog, files, &mut [0; 64]).unwrap();
    let original = regular_file(&root.join("PARTIAL.RAF"));
    let range = photo.information().embedded_image.unwrap();
    assert!(range.offset as usize + range.bytes as usize > original.len());
    assert_eq!((photo.information().image_width, photo.information().image_height), (416, 304));
    assert!(matches!(photo.open_source(PhotoSource::Embedded), Err(BrowseError::Media(MediaError::Truncated))));
    let full = source(&mut photo, PhotoSource::Full, &original);
    let preview = source(&mut photo, PhotoSource::Preview, &inputs.thumbnail);
    drop(photo);
    retired(files, &[full, preview]);

    browse.select(catalog, &name("NOPREV.RAF")).unwrap();
    let mut photo = browse.inspect_current(catalog, files, &mut [0; 64]).unwrap();
    assert!(photo.information().thumbnail.is_none());
    assert!(matches!(photo.open_source(PhotoSource::Preview), Err(BrowseError::PreviewUnavailable)));
    let full = source(&mut photo, PhotoSource::Full, &regular_file(&root.join("NOPREV.RAF")));
    let embedded = source(&mut photo, PhotoSource::Embedded, &regular_file(&root.join("embedded-base.jpg")));
    drop(photo);
    retired(files, &[full, embedded]);

    browse.select(catalog, &name("OUTSIDE.RAF")).unwrap();
    let mut photo = browse.inspect_current(catalog, files, &mut [0; 64]).unwrap();
    let jpeg = photo.information().embedded_image.unwrap();
    let thumbnail = photo.information().thumbnail.unwrap();
    let original = regular_file(&root.join("OUTSIDE.RAF"));
    assert!(thumbnail.offset >= jpeg.offset + jpeg.bytes);
    assert!((thumbnail.offset + thumbnail.bytes) as usize <= original.len());
    // The shared parser intentionally reports absolute file offsets, even for partial RAF metadata.
    assert!(matches!(photo.open_source(PhotoSource::Preview), Err(BrowseError::Media(MediaError::Truncated))));
    let full = source(&mut photo, PhotoSource::Full, &original);
    let embedded = source(&mut photo, PhotoSource::Embedded, &regular_file(&root.join("outside-embedded.jpg")));
    drop(photo);
    retired(files, &[full, embedded]);

    for (filename, expected) in [("OUTFILE.RAF", MediaError::Truncated), ("SHORT.RAF", MediaError::Truncated),
        ("BADHDR.RAF", MediaError::InvalidSignature), ("BADHDR.JPG", MediaError::InvalidSignature)] {
        browse.select(catalog, &name(filename)).unwrap();
        assert!(matches!(browse.inspect_current(catalog, files, &mut [0; 64]), Err(BrowseError::Media(error)) if error == expected));
        assert_eq!(browse.current(catalog).unwrap().unwrap().name, name(filename));
        let handle = read_exact(browse.open_current(catalog, files).unwrap(), &regular_file(&root.join(filename)));
        retired(files, &[handle]);
    }
    println!("controls: partial declaration keeps Full/Preview, no thumbnail has no Preview, out-of-embedded thumbnail refused, bad ranges/signatures do not fall back");
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    assert_eq!(args.len(), 4);
    let op = args[0].to_str().unwrap();
    let root = Path::new(&args[3]);
    let inputs = Inputs::load(root);
    let mut image = regular_file(Path::new(&args[1]));
    assert_eq!(image.len(), 16 * 1024 * 1024);
    let backing = SectorCount(u32::try_from(image.len() / 512).unwrap());
    let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
    let catalog = mount_fat16(&mut volume, backing, Drive::parse(b'A').unwrap()).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let (before, after) = match op {
        "protect-raf" => ((false, false), (false, true)),
        "protect-jpg" => ((false, true), (true, false)),
        "restore" => ((true, false), (false, false)),
        "verify" => ((false, false), (false, false)),
        _ => panic!("fixture operation"),
    };
    exercise_pair(&mut worker, &inputs, before, after);
    println!("{op}: mounted FAT16, same-stem JPG/RAF navigation both directions; exact original, embedded JPEG and preview bytes/EOF; protection {before:?} -> {after:?}");
    if op == "verify" {
        exercise_receipts(&mut worker, &inputs);
        let (catalog, files) = worker.file_context();
        exercise_controls(catalog, files, root, &inputs);
        drop(worker);
        assert_eq!(image, regular_file(Path::new(&args[1])));
    } else {
        fs::OpenOptions::new().write(true).create_new(true).open(&args[2]).unwrap().write_all(&image).unwrap();
    }
}
