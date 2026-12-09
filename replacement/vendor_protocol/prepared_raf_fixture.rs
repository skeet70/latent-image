//! Host save of independently prepared bytes on a fresh FAT16 card.
use std::{fs, io::Write};
use xm1_develop_save::SaveRequest;
use xm1_save_file_machine::machine::WorkerCompletion;
use xm1_save_portable::contract::*;
use xm1_sector_save::{FrameNumber, HeaderNumberProfile, ModeChange, NumberPair, NumberedSaveOwner, NumberingError};
use xm1_settings_storage_core::mirror::{DeviceStatus, NumberField, NumberFieldOutcome};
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
mod profile_fixture_support;
mod save_fixture_support;
use profile_fixture_support::{checked_header, with_retained_header, write_header};
use save_fixture_support::PreparedFrame;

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
    assert!(matches!(args.len(), 5 | 11));
    let op = args[0].as_str();
    let mut image = fs::read(&args[1]).unwrap();
    let original = fs::read(&args[3]).unwrap();
    let jpeg = fs::read(&args[4]).unwrap();
    let sectors = SectorCount(u32::try_from(image.len() / 512).unwrap());
    let drive = Drive::parse(b'A').unwrap();
    let primary = op == "primary";
    let saved = matches!(op, "raw" | "primary");
    // Only the initial seed and explicit operator mode choices are supplied.
    // Each subsequent fresh mount consumes the previous driver's actual header.
    let parse_mode = |mode: &str| match mode {
        "CONT" => FrameNumber::Continuous,
        "RENEW" => FrameNumber::Renew,
        _ => panic!("unknown numbering mode"),
    };
    let (previous_mode, mode, retained_input, retained_output, pair) = if args.len() == 11 {
        assert!(saved);
        (parse_mode(&args[5]), parse_mode(&args[6]), args[7].as_str(), Some(args[8].as_str()),
            NumberPair { directory: args[9].parse().unwrap(), file: args[10].parse().unwrap() })
    } else {
        (FrameNumber::Continuous, FrameNumber::Continuous, "-", None, NumberPair { directory: 100, file: 1 })
    };
    let directory = format!("A:/DCIM/{:03}_FUJI", pair.directory);
    let basename = format!("DSCF{:04}", pair.file);
    let name = format!("{basename}.{}", if primary { "JPG" } else { "RAF" });
    let bytes = if primary { &jpeg } else { &original };
    let changed = previous_mode != mode;
    with_retained_header(retained_input, false, |backing, initial| {
        let mut observations = Vec::new();
        {
            let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
            let catalog = mount_fat16(&mut volume, sectors, drive).unwrap();
            let mut worker = SectorFileWorker::new(catalog).unwrap();
            let mut profile = HeaderNumberProfile::new(backing, |field, outcome| observations.push((field, outcome)));
            let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, previous_mode);
            assert_eq!(owner.apply_configuration(mode), Ok(if changed { ModeChange::Applied } else { ModeChange::Unchanged }));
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
        let fields: Vec<_> = observations.iter().map(|(field, _)| *field).collect();
        let mut expected_fields = Vec::new();
        if changed {
            // The session's sole CONT change is on populated A, with the
            // independently seeded highest filename immediately before its save.
            let applied = if mode == FrameNumber::Renew { NumberPair { directory: 100, file: 0 } }
                else { NumberPair { directory: pair.directory, file: pair.file - 1 } };
            expected_fields.extend([NumberField::Directory(applied.directory), NumberField::File(applied.file)]);
        }
        if saved { expected_fields.extend([NumberField::Directory(pair.directory), NumberField::File(pair.file)]); }
        assert_eq!(fields, expected_fields);
        assert!(observations.iter().all(|(_, outcome)| matches!(outcome, NumberFieldOutcome::Accepted { synchronized }
            if synchronized.iter().flatten().all(|entry| entry.status == DeviceStatus(0)))));
        let retained = checked_header(backing, &initial, if saved { pair } else { NumberPair { directory: 100, file: 0 } }, false);
        if !saved { assert_eq!(retained, initial); }
        if let Some(output) = retained_output {
            write_header(output, &retained);
            println!("mode {:?} -> {:?}: {} observed header field operations; actual driver bytes retained", previous_mode, mode, fields.len());
        }
    });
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
