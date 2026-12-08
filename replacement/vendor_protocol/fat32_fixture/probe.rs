use std::{fs, io::Write, path::Path};
use xm1_vendor_protocol::{
    filesystem_catalog::{Catalog, Drive, EntryName, MediaPath},
    filesystem_file_cpu::{FileCpu, FileError},
    filesystem_format::SectorCount,
    filesystem_mount::mount_fat32,
    filesystem_runtime::HostVolume,
    filesystem_worker::SectorFileWorker,
    playback_browse::{Direction, PhotoSource, PlaybackBrowse},
};
use xm1_sector_save::{FrameNumber, NumberPair, NumberedSaveOwner};
#[path = "../save_fixture_support.rs"]
mod save_fixture_support;
use save_fixture_support::{Profile, save_one};

struct Frame {
    name: EntryName,
    path: String,
    bytes: Vec<u8>,
    dimensions: (u32, u32),
}
fn regular_file(path: &str) -> Vec<u8> {
    assert!(fs::metadata(path).unwrap().is_file());
    fs::read(path).unwrap()
}
fn browse(catalog: &mut Catalog<'_, HostVolume<'_>>, directory: &str, frames: &[Frame]) {
    let mut files = FileCpu::new(catalog.layout(), None).unwrap();
    let directory = MediaPath::parse(directory).unwrap();
    let mut browse = PlaybackBrowse::open(catalog, directory, None).unwrap();
    for index in (0..frames.len()).rev() {
        let expected = &frames[index];
        let mut photo = browse.inspect_current(catalog, &mut files, &mut [0; 32]).unwrap();
        assert_eq!(photo.entry().name, expected.name);
        assert_eq!(photo.entry().size.0, expected.bytes.len() as u64);
        let info = photo.information();
        assert_eq!((info.image_width, info.image_height), expected.dimensions);
        let mut reader = photo.open_source(PhotoSource::Full).unwrap();
        let mut position = 0;
        let mut chunk = [0; 777];
        while position < expected.bytes.len() {
            let n = reader.read(&mut chunk).unwrap();
            assert!(n > 0);
            assert_eq!(&chunk[..n], &expected.bytes[position..position+n]);
            position += n;
        }
        assert_eq!(reader.read(&mut chunk), Err(FileError::EndOfFile));
        assert_eq!(reader.close().unwrap().status, 0);
        drop(photo);
        if index > 0 { browse.step(catalog, Direction::Previous).unwrap().unwrap(); }
    }
    assert_eq!(browse.step(catalog, Direction::Previous).unwrap(), None);
}
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert_eq!(args.len(), 15);
    let mut image = regular_file(&args[1]);
    let backing = SectorCount(u32::try_from(image.len() / 512).unwrap());
    let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
    let mut catalog = mount_fat32(&mut volume, backing, Drive::parse(b'A').unwrap()).unwrap();
    let layout = catalog.layout();
    println!("geometry {} {} {} {} {} {} {}", layout.volume_sectors.0, layout.fat_start.0,
        layout.fat_sectors.0, layout.data_start.0, layout.root.0, layout.cluster_sectors, layout.clusters);
    let frames: Vec<_> = args[3..].chunks_exact(3).enumerate().map(|(index, fields)| {
        let name = Path::new(&fields[0]).file_name().unwrap().to_str().unwrap();
        let bytes = regular_file(&fields[0]);
        assert!(bytes.len() > usize::from(layout.sector_bytes) * usize::from(layout.cluster_sectors));
        Frame { name: EntryName::parse(name).unwrap(), path: format!("A:/DCIM/{}_FUJI/{name}", if index < 2 {100} else {101}),
            bytes, dimensions: (fields[1].parse().unwrap(), fields[2].parse().unwrap()) }
    }).collect();
    browse(&mut catalog, "A:/DCIM/100_FUJI", &frames[..2]);
    match args[0].as_str() {
        "verify" => { browse(&mut catalog, "A:/DCIM/101_FUJI", &frames[2..]); return; }
        "save" => {
            let mut worker = SectorFileWorker::new(catalog).unwrap();
            let mut profile = Profile::new(NumberPair { directory: 100, file: 999 });
            let mut pairs = Vec::new();
            {
                let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, FrameNumber::Continuous);
                for frame in &frames[2..] {
                    let selected = save_one(&mut owner, &frame.bytes, false);
                    assert_eq!(selected.as_str(), frame.path);
                    pairs.push(selected.pair());
                }
            }
            assert_eq!(profile.writes, pairs);
            assert_eq!(profile.pair, *pairs.last().unwrap());
            assert_eq!(profile.reads, 2);
            assert_eq!(profile.resets, 0);
        }
        _ => panic!("operation"),
    }
    fs::OpenOptions::new().write(true).create_new(true).open(&args[2]).unwrap().write_all(&image).unwrap();
}
