//! Host save of independently prepared bytes on a fresh FAT16 card.
use std::{fs, io::Write};
use xm1_develop_save::SaveRequest;
use xm1_save_file_machine::machine::WorkerCompletion;
use xm1_save_portable::contract::*;
use xm1_sector_save::{FrameNumber, NumberPair, NumberedSaveOwner, NumberingError};
use xm1_vendor_protocol::{
    filesystem_catalog::{CatalogError, Drive, EntryName, MediaPath},
    filesystem_file_cpu::{FileCpu, FileError},
    filesystem_format::SectorCount,
    filesystem_mount::mount_fat16,
    filesystem_runtime::HostVolume,
    filesystem_worker::SectorFileWorker,
    media_parser::{MediaFormat, ThumbRange},
    playback_browse::{MediaReader, PhotoSource, PlaybackBrowse},
};
mod save_fixture_support;
use save_fixture_support::{PreparedFrame, Profile};

fn read_exact(mut reader: MediaReader<'_, HostVolume<'_>>, expected: &[u8]) {
    let mut pos = 0;
    while pos < expected.len() {
        let mut chunk = [0xa5; 777];
        let n = reader.read(&mut chunk).unwrap();
        assert_eq!(n, (expected.len() - pos).min(chunk.len()));
        assert_eq!(&chunk[..n], &expected[pos..pos+n]);
        assert!(chunk[n..].iter().all(|&byte| byte == 0xa5));
        pos += n;
    }
    assert_eq!(reader.read(&mut [0]), Err(FileError::EndOfFile));
    assert_eq!(reader.close().unwrap().status, 0);
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert!(matches!(args.len(), 5 | 10));
    let op = args[0].as_str();
    let mut image = fs::read(&args[1]).unwrap();
    let original = fs::read(&args[3]).unwrap();
    let jpeg = fs::read(&args[4]).unwrap();
    let sectors = SectorCount(u32::try_from(image.len() / 512).unwrap());
    let drive = Drive::parse(b'A').unwrap();
    let primary = op == "primary";
    let saved = matches!(op, "raw" | "primary");
    // Explicitly supplied host profile and expected pair for fresh card mounts.
    // The five-argument operations retain their original empty-card controls.
    let (mode, prior, pair) = if args.len() == 10 {
        let mode = match args[5].as_str() {
            "CONT" => FrameNumber::Continuous,
            "RENEW" => FrameNumber::Renew,
            _ => panic!("unknown numbering mode"),
        };
        (mode,
            NumberPair { directory: args[6].parse().unwrap(), file: args[7].parse().unwrap() },
            NumberPair { directory: args[8].parse().unwrap(), file: args[9].parse().unwrap() })
    } else {
        (FrameNumber::Continuous, NumberPair { directory: 0, file: 0 }, NumberPair { directory: 100, file: 1 })
    };
    let directory = format!("A:/DCIM/{:03}_FUJI", pair.directory);
    let basename = format!("DSCF{:04}", pair.file);
    let name = format!("{basename}.{}", if primary { "JPG" } else { "RAF" });
    let bytes = if primary { &jpeg } else { &original };
    let mut profile = Profile::new(prior);
    {
        let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
        let catalog = mount_fat16(&mut volume, sectors, drive).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, mode);
        let selected = owner.select().unwrap();
        assert_eq!(selected.pair(), pair);
        assert_eq!(selected.base(), format!("{directory}/{basename}"));
        let buffers: Vec<_> = bytes.chunks(4096).collect();
        let mut context = if primary { PreparedFrame::new(false) } else { PreparedFrame::raw(op != "not-admitted", op == "bypass") };
        let kind = if op == "unsupported" { SaveRequest::Other(3) } else if primary { SaveRequest::Primary } else { SaveRequest::Raw };
        let bank = if primary { DescriptorBank::BANK0 } else { DescriptorBank::BANK2 };
        let outcome = owner.save_prepared(&selected, &buffers, &mut context,
            |report| panic!("unexpected media report {report:?}"), kind, bank, StorageVariant::Direct, RawStatus(2));
        if op == "unsupported" {
            assert!(matches!(outcome, Err(NumberingError::UnsupportedRequest)));
        } else {
            let (session, result) = outcome.unwrap();
            assert_eq!(result, Ok(0));
            assert!(!session.registered() && session.handle().is_none());
            if saved {
                let expected = format!("{directory}/{name}");
                assert_eq!(session.saved_path(), Some(expected.as_str()));
                assert_eq!(session.result(), Some(0));
                assert!(matches!(session.last_completion(), Some(WorkerCompletion::Closed(reply)) if reply.status == 0));
                assert_eq!(context.completed, Some(true));
            } else {
                assert_eq!(session.resolved_path(), None);
                assert_eq!(session.saved_path(), None);
                assert_eq!(session.result(), None);
                if op == "not-admitted" { assert!(context.advanced); assert_eq!(context.completed, None); }
                else { assert_eq!(context.completed, Some(true)); }
            }
        }
    }
    assert_eq!(profile.writes, if saved { vec![pair] } else { vec![] });
    assert_eq!(profile.reads, usize::from(mode == FrameNumber::Continuous));
    assert_eq!(profile.resets, 0);
    assert_eq!(profile.pair, if saved { pair } else { prior });
    {
        let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
        let mut catalog = mount_fat16(&mut volume, sectors, drive).unwrap();
        let directory = MediaPath::parse(&directory).unwrap();
        for extension in ["JPG", "RAF"] {
            let candidate = format!("{basename}.{extension}");
            let path = directory.join(&EntryName::parse(&candidate).unwrap()).unwrap();
            if saved && candidate == name { assert_eq!(catalog.resolve(&path).unwrap().size.0, bytes.len() as u64); }
            else { assert_eq!(catalog.resolve(&path), Err(CatalogError::NotFound)); }
        }
        if saved {
            let mut files = FileCpu::new(catalog.layout(), None).unwrap();
            let entry = EntryName::parse(&name).unwrap();
            let browse = PlaybackBrowse::open(&mut catalog, directory, Some(&entry)).unwrap();
            let mut photo = browse.inspect_current(&mut catalog, &mut files, &mut [0; 64]).unwrap();
            assert_eq!(photo.entry().name, entry);
            let info = photo.information();
            assert_eq!((info.image_width, info.image_height), (416, 304));
            assert_eq!(info.format, if primary { MediaFormat::Jpeg } else { MediaFormat::Raf });
            read_exact(photo.open_source(PhotoSource::Full).unwrap(), bytes);
            if !primary {
                assert_eq!(photo.information().embedded_image, Some(ThumbRange { offset: 525, bytes: jpeg.len() as u32 }));
                read_exact(photo.open_source(PhotoSource::Embedded).unwrap(), &jpeg);
            }
        }
    }
    fs::OpenOptions::new().create_new(true).write(true).open(&args[2]).unwrap().write_all(&image).unwrap();
    if saved {
        println!("{op}: resolved {directory}/{name}, close/profile and remounted catalogue checked");
    } else {
        println!("{op}: no saved path, no profile update or output file");
    }
}
