//! Host-only FRAME erase on independently populated FAT16 media.
use std::{fs, io::Write, path::Path};
use xm1_vendor_protocol::filesystem_catalog::{Catalog, CatalogError, Drive, EntryName, MediaPath};
use xm1_vendor_protocol::filesystem_file_cpu::{FileCpu, FileError, OpenMode};
use xm1_vendor_protocol::filesystem_format::SectorCount;
use xm1_vendor_protocol::filesystem_mount::mount_fat16;
use xm1_vendor_protocol::filesystem_runtime::HostVolume;
use xm1_vendor_protocol::filesystem_worker::{SectorFileWorker, completion::{ClientStatus, RawStatus, translate}};
use xm1_vendor_protocol::playback_browse::{Direction, PhotoSource, PlaybackBrowse};

const DIR: &str = "A:/DCIM/100_FUJI";
const TARGET: &str = "DSCF0002.RAF";
const TARGET_PATH: &str = "A:/DCIM/100_FUJI/DSCF0002.RAF";
const SIBLING: &str = "DSCF0002.JPG";
const FIRST: &str = "DSCF0001.JPG";
const LAST: &str = "DSCF0003.JPG";

fn name(value: &str) -> EntryName { EntryName::parse(value).unwrap() }
fn regular_file(path: &Path) -> Vec<u8> {
    assert!(fs::metadata(path).unwrap().is_file(), "fixture must be a regular file");
    fs::read(path).unwrap()
}

fn read_selected(browse: &PlaybackBrowse, catalog: &mut Catalog<'_, HostVolume<'_>>, files: &mut FileCpu,
    root: &Path, filename: &str) {
    let expected = regular_file(&root.join(filename));
    let mut photo = browse.inspect_current(catalog, files, &mut [0; 64]).unwrap();
    assert_eq!(photo.entry().name, name(filename));
    assert_eq!(photo.entry().size.0, expected.len() as u64);
    let mut reader = photo.open_source(PhotoSource::Full).unwrap();
    let mut at = 0;
    while at < expected.len() {
        let mut bytes = [0xa5; 777];
        let count = reader.read(&mut bytes).unwrap();
        assert_eq!(count, (expected.len() - at).min(bytes.len()));
        assert_eq!(&bytes[..count], &expected[at..at + count]);
        assert!(bytes[count..].iter().all(|&byte| byte == 0xa5));
        at += count;
    }
    assert_eq!(reader.read(&mut [0]), Err(FileError::EndOfFile));
    let close = reader.close().unwrap();
    assert_eq!(close.status, 0);
    drop(photo);
    assert_eq!(files.stat(close.handle), Err(FileError::InvalidHandle));
}

fn exercise(op: &str, mut worker: SectorFileWorker<'_, HostVolume<'_>>, root: &Path) {
    let dir = MediaPath::parse(DIR).unwrap();
    let target = name(TARGET);
    let sibling = name(SIBLING);
    let mut browse = PlaybackBrowse::open(worker.catalog(), dir, None).unwrap();
    assert_eq!(browse.current(worker.catalog()).unwrap().unwrap().name, name(LAST));
    if op == "verify" {
        assert_eq!(worker.catalog().resolve(&MediaPath::parse(TARGET_PATH).unwrap()), Err(CatalogError::NotFound));
        assert_eq!(browse.select(worker.catalog(), &target), Err(CatalogError::NotFound));
        assert_eq!(browse.current(worker.catalog()).unwrap().unwrap().name, name(LAST));
        let (mut catalog, mut files) = worker.into_parts();
        for filename in [LAST, SIBLING, FIRST] {
            assert_eq!(browse.current(&mut catalog).unwrap().unwrap().name, name(filename));
            read_selected(&browse, &mut catalog, &mut files, root, filename);
            if filename != FIRST { browse.step(&mut catalog, Direction::Previous).unwrap().unwrap(); }
        }
        assert_eq!(browse.step(&mut catalog, Direction::Previous).unwrap(), None);
        assert_eq!(browse.step(&mut catalog, Direction::Next).unwrap().unwrap().name, sibling);
        assert_eq!(browse.step(&mut catalog, Direction::Next).unwrap().unwrap().name, name(LAST));
        println!("reopened: target absent, three surviving JPEG streams exact, both navigation directions skip removed RAF");
        return;
    }
    let handle = if op == "in-use" {
        let reply = worker.open(TARGET_PATH, OpenMode::Read);
        assert_eq!(reply.status.unwrap().status, ClientStatus::OK);
        Some(reply.value.unwrap())
    } else { None };
    let mut frame = browse.enter_frame_erase(&mut worker);
    assert_eq!(frame.step(Direction::Previous).unwrap().unwrap().name, target);
    assert_eq!(frame.step(Direction::Previous).unwrap().unwrap().name, sibling);
    assert_eq!(frame.step(Direction::Next).unwrap().unwrap().name, target);
    let selected = frame.select(&name("dscf0002.raf")).unwrap();
    assert_eq!(selected.name, target);
    assert_eq!(selected.attributes.protected(), op == "protected");
    assert!(selected.size.0 > 512);
    match op {
        "leave" => {
            frame.leave();
            assert_eq!(browse.current(worker.catalog()).unwrap(), Some(selected));
            println!("leave-before-OK: no removal, selected RAF retained");
        }
        "protected" => {
            let reply = frame.confirm().unwrap();
            assert_eq!(reply.value, 0);
            assert_eq!(reply.status, Ok(translate(RawStatus(17))));
            assert_eq!(frame.current().unwrap(), Some(selected));
            frame.leave();
            println!("protected: worker return 0, translated raw 17 refusal, selection retained");
        }
        "in-use" => {
            let reply = frame.confirm().unwrap();
            assert_eq!(reply.value, 0);
            assert_eq!(reply.status, Err(CatalogError::FileInUse));
            assert_eq!(frame.current().unwrap(), Some(selected));
            frame.leave();
            let handle = handle.unwrap();
            assert_eq!(worker.stat(handle).unwrap().bytes, selected.size.0);
            assert_eq!(worker.close(handle).status.unwrap().status, ClientStatus::OK);
            assert_eq!(worker.stat(handle), Err(FileError::InvalidHandle));
            println!("in-use: worker return 0, shared open-file admission refused, handle and selection retained");
        }
        "delete" => {
            let reply = frame.confirm().unwrap();
            assert_eq!(reply.value, 0);
            assert_eq!(reply.status, Ok(translate(RawStatus(0))));
            assert_eq!(frame.current().unwrap(), None);
            assert_eq!(frame.confirm(), Err(CatalogError::NotFound));
            assert_eq!(frame.step(Direction::Previous).unwrap(), None);
            assert_eq!(frame.step(Direction::Next).unwrap(), None);
            assert_eq!(frame.select(&target), Err(CatalogError::NotFound));
            assert_eq!(frame.current().unwrap(), None);
            assert_eq!(frame.select(&sibling).unwrap().name, sibling);
            frame.leave();
            println!("MENU/OK: one admitted removal, translated success, no implicit survivor; explicit sibling reselection");
        }
        _ => panic!("fixture operation"),
    }
    let (mut catalog, mut files) = worker.into_parts();
    if op == "delete" {
        assert_eq!(catalog.resolve(&MediaPath::parse(TARGET_PATH).unwrap()), Err(CatalogError::NotFound));
        read_selected(&browse, &mut catalog, &mut files, root, SIBLING);
    } else {
        assert_eq!(catalog.resolve(&MediaPath::parse(TARGET_PATH).unwrap()).unwrap(), selected);
        read_selected(&browse, &mut catalog, &mut files, root, TARGET);
    }
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    assert_eq!(args.len(), 4);
    let op = args[0].to_str().unwrap();
    let mut image = regular_file(Path::new(&args[1]));
    assert_eq!(image.len(), 16 * 1024 * 1024);
    let backing = SectorCount(u32::try_from(image.len() / 512).unwrap());
    let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
    let catalog = mount_fat16(&mut volume, backing, Drive::parse(b'A').unwrap()).unwrap();
    exercise(op, SectorFileWorker::new(catalog).unwrap(), Path::new(&args[3]));
    if op != "verify" {
        fs::OpenOptions::new().write(true).create_new(true).open(&args[2]).unwrap().write_all(&image).unwrap();
    }
}
