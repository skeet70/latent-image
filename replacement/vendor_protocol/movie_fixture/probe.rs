//! Regular host image consumer; movie selection and source bytes, not decoding.
use std::{fs, path::Path};
use xm1_vendor_protocol::{
    filesystem_catalog::{Catalog, CatalogError, Drive, EntryName, MediaPath},
    filesystem_file_cpu::{FileCpu, FileError},
    filesystem_format::SectorCount,
    filesystem_mount::mount_fat16,
    filesystem_runtime::HostVolume,
    filesystem_worker::SectorFileWorker,
    media_parser::{MediaError, MediaFormat},
    playback_browse::{BrowseError, Direction, MovieBrowse, PlaybackBrowse},
};

fn name(text: &str) -> EntryName { EntryName::parse(text).unwrap() }
fn read_file(path: &str) -> Vec<u8> {
    assert!(fs::metadata(path).unwrap().is_file());
    fs::read(path).unwrap()
}

struct Movie {
    name: EntryName,
    bytes: Vec<u8>,
    width: u32,
    height: u32,
    rate: u32,
    channels: u16,
}
impl Movie {
    fn from_args(args: &[String]) -> Self {
        Self {
            name: name(Path::new(&args[0]).file_name().unwrap().to_str().unwrap()),
            bytes: read_file(&args[0]),
            width: args[1].parse().unwrap(), height: args[2].parse().unwrap(),
            rate: args[3].parse().unwrap(), channels: args[4].parse().unwrap(),
        }
    }
}

fn verify(browse: &MovieBrowse, catalog: &mut Catalog<'_, HostVolume<'_>>, files: &mut FileCpu,
    movie: &Movie, label: &str) {
    let mut selected = browse.inspect_current(catalog, files, &mut [0; 64]).unwrap();
    assert_eq!(selected.entry().name, movie.name);
    let info = selected.information();
    assert_eq!(info.format, MediaFormat::Movie);
    assert_eq!((info.image_width, info.image_height, info.sample_rate, info.sample_format),
        (movie.width, movie.height, movie.rate, movie.channels));
    let mut reader = selected.open_source().unwrap();
    assert_eq!(reader.metadata().unwrap().name, movie.name);
    let mut output = [0; 997];
    let mut at = 0;
    while at < movie.bytes.len() {
        let count = reader.read(&mut output).unwrap();
        assert!(count != 0);
        assert_eq!(&output[..count], &movie.bytes[at..at + count]);
        at += count;
    }
    assert_eq!(reader.read(&mut output), Err(FileError::EndOfFile));
    let closed = reader.close().unwrap();
    assert_eq!(closed.status, 0);
    drop(selected);
    assert_eq!(files.stat(closed.handle), Err(FileError::InvalidHandle));
    println!("{label}: {} bytes, {}x{}, {} Hz, {} channels; exact selected stream and EOF", at, movie.width, movie.height, movie.rate, movie.channels);
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert_eq!(args.len(), 11);
    let first = Movie::from_args(&args[1..6]);
    let second = Movie::from_args(&args[6..11]);
    let bad = name("BROKEN.MOV");
    let jpg = name("DSCF0001.JPG");
    let raf = name("DSCF0001.RAF");
    let directory = MediaPath::parse("A:/DCIM/100_FUJI").unwrap();
    let mut image = read_file(&args[0]);
    let sectors = SectorCount(u32::try_from(image.len() / 512).unwrap());
    {
        let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
        let catalog = mount_fat16(&mut volume, sectors, Drive::parse(b'A').unwrap()).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        let mut photo = PlaybackBrowse::open(worker.catalog(), directory, None).unwrap();
        assert_eq!(photo.current(worker.catalog()).unwrap().unwrap().name, raf);
        assert_eq!(photo.step(worker.catalog(), Direction::Previous).unwrap().unwrap().name, jpg);
        assert_eq!(photo.step(worker.catalog(), Direction::Previous).unwrap(), None);
        assert_eq!(photo.select(worker.catalog(), &first.name), Err(CatalogError::NotFound));
        let mut erase = photo.enter_frame_erase(&mut worker);
        assert_eq!(erase.select(&second.name), Err(CatalogError::NotFound));
        assert_eq!(erase.current().unwrap().unwrap().name, jpg);
        erase.leave();
        assert_eq!(photo.step(worker.catalog(), Direction::Next).unwrap().unwrap().name, raf);
        assert_eq!(photo.step(worker.catalog(), Direction::Next).unwrap(), None);

        let (mut catalog, mut files) = worker.into_parts();
        let mut movies = MovieBrowse::open(&mut catalog, directory, None).unwrap();
        assert_eq!(movies.current(&mut catalog).unwrap().unwrap().name, bad);
        assert_eq!(movies.step(&mut catalog, Direction::Previous).unwrap().unwrap().name, second.name);
        verify(&movies, &mut catalog, &mut files, &second, "second MOV (mixed case)");
        assert_eq!(movies.step(&mut catalog, Direction::Previous).unwrap().unwrap().name, first.name);
        assert_eq!(movies.step(&mut catalog, Direction::Previous).unwrap(), None);
        verify(&movies, &mut catalog, &mut files, &first, "first MOV (same stem as photos)");
        for excluded in [jpg, raf, name("SKIP.MP4"), name("DIR.MOV")] {
            assert_eq!(movies.select(&mut catalog, &excluded), Err(CatalogError::NotFound));
        }
        assert_eq!(movies.current(&mut catalog).unwrap().unwrap().name, first.name);
        assert_eq!(movies.step(&mut catalog, Direction::Next).unwrap().unwrap().name, second.name);
        assert_eq!(movies.step(&mut catalog, Direction::Next).unwrap().unwrap().name, bad);
        assert_eq!(movies.step(&mut catalog, Direction::Next).unwrap(), None);
        assert!(matches!(movies.inspect_current(&mut catalog, &mut files, &mut [0; 64]),
            Err(BrowseError::Media(MediaError::Truncated))));
        assert_eq!(movies.current(&mut catalog).unwrap().unwrap().name, bad);
        println!("truncated MOV inspection refused, selection unchanged; JPG/RAF/MP4/directory excluded from Movies and MOV excluded from Photos/FRAME erase");
        movies.select(&mut catalog, &first.name).unwrap();
        verify(&movies, &mut catalog, &mut files, &first, "explicit first MOV reselection");
        let empty = MovieBrowse::open(&mut catalog, directory.join(&name("DIR.MOV")).unwrap(), None).unwrap();
        assert_eq!(empty.current(&mut catalog).unwrap(), None);
        assert!(matches!(empty.inspect_current(&mut catalog, &mut files, &mut [0; 64]),
            Err(BrowseError::Catalog(CatalogError::NotFound))));
    }
    assert_eq!(image, read_file(&args[0]));
}
