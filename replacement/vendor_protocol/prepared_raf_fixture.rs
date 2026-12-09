//! Host save of independently prepared bytes on a fresh FAT16 card.
use std::{fs, io::Write};
use xm1_develop_save::SaveRequest;
use xm1_save_file_machine::machine::{SaveSessionError, WorkerCompletion};
use xm1_save_portable::{contract::*, session::SessionError};
use xm1_sector_save::{FrameNumber, HeaderNumberProfile, ModeChange, NumberPair, NumberProfile, NumberedSaveOwner, NumberingError,
    PreparedMember, PreparedMemberOutcome, PreparedPairState, SectorSaveError};
use xm1_settings_storage_core::mirror::{DeviceStatus, NumberField, NumberFieldOutcome};
use xm1_vendor_protocol::{
    filesystem_catalog::{CatalogError, Drive, EntryName, MediaPath},
    filesystem_file_cpu::{FileCpu, FileError},
    filesystem_format::SectorCount,
    filesystem_mount::mount_fat16,
    filesystem_runtime::{HostVolume, SectorIo},
    filesystem_worker::SectorFileWorker,
    media_parser::{MediaFormat, ThumbRange},
    playback_browse::{MediaReader, PhotoSource, PlaybackBrowse},
};
mod profile_fixture_support;
mod save_fixture_support;
use profile_fixture_support::{checked_header, with_retained_header, write_header};
use save_fixture_support::{FailingVolume, PreparedFrame};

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

fn assert_member_written(member: &PreparedMemberOutcome<'_>, path: &str) {
    assert_eq!(member.result, Ok(0));
    assert_eq!(member.session.saved_path(), Some(path));
    assert_eq!(member.session.result(), Some(0));
    assert!(!member.session.registered() && member.session.handle().is_none());
    assert!(matches!(member.session.last_completion(), Some(WorkerCompletion::Closed(reply)) if reply.status == 0));
}

fn pair_on_volume<I: SectorIo, P: NumberProfile>(volume: &mut I, sectors: SectorCount, profile: &mut P,
    op: &str, pair: NumberPair, primary_bytes: &[u8], raw_bytes: &[u8]) {
    let drive = Drive::parse(b'A').unwrap();
    let catalog = mount_fat16(volume, sectors, drive).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let primary_buffers: Vec<_> = primary_bytes.chunks(4096).collect();
    let raw_buffers: Vec<_> = raw_bytes.chunks(4096).collect();
    let mut primary = if op == "pair-first-bypass" { PreparedFrame::primary_bypass() } else { PreparedFrame::new(op == "pair-first-interrupted") };
    let mut raw = PreparedFrame::raw(true, op == "pair-second-bypass");
    let mut owner = NumberedSaveOwner::new(&mut worker, profile, FrameNumber::Continuous);
    let selected = owner.select().unwrap();
    assert_eq!(selected.pair(), pair);
    let jpg = format!("{}.JPG", selected.base());
    let raf = format!("{}.RAF", selected.base());
    let mut reports = Vec::new();
    let outcome = owner.save_prepared_pair(&selected,
        PreparedMember { buffers: &primary_buffers, context: &mut primary, variant: StorageVariant::Direct, cached_status: RawStatus(2) },
        PreparedMember { buffers: &raw_buffers, context: &mut raw, variant: StorageVariant::Direct, cached_status: RawStatus(2) },
        |report| reports.push(report)).unwrap();
    assert_eq!(outcome.pair, pair);
    assert!(reports.is_empty());
    assert_eq!(primary.admission_attempts, 1);
    let primary_written = !matches!(op, "pair-first-bypass" | "pair-first-interrupted");
    if primary_written {
        assert_member_written(&outcome.primary, &jpg);
        assert_eq!(primary.completed, Some(true));
        assert_eq!(raw.admission_attempts, 1);
    } else {
        assert_eq!(outcome.primary.result, Ok(0));
        assert_eq!(outcome.primary.session.saved_path(), None);
        assert!(!outcome.primary.session.registered() && outcome.primary.session.handle().is_none());
        assert!(outcome.raw.is_none());
        assert_eq!(raw.admission_attempts, 0);
        assert_eq!(raw.completed, None);
        assert_eq!(outcome.state, PreparedPairState::Incomplete);
        if op == "pair-first-interrupted" {
            assert!(outcome.primary.session.cancel_finished());
            assert!(matches!(outcome.primary.session.last_completion(), Some(WorkerCompletion::Deleted(reply)) if reply.status == 0));
            assert_eq!(primary.completed, Some(false));
        } else {
            assert_eq!(outcome.primary.session.resolved_path(), None);
            assert_eq!(primary.completed, Some(true));
        }
    }
    match op {
        "pair-complete" => {
            assert_eq!(outcome.state, PreparedPairState::Complete);
            assert_member_written(outcome.raw.as_ref().unwrap(), &raf);
            assert_eq!(raw.completed, Some(true));
        }
        "pair-second-bypass" => {
            assert_eq!(outcome.state, PreparedPairState::Incomplete);
            let member = outcome.raw.as_ref().unwrap();
            assert_eq!(member.result, Ok(0));
            assert_eq!(member.session.saved_path(), None);
            assert_eq!(member.session.resolved_path(), None);
            assert!(!member.session.registered() && member.session.handle().is_none());
            assert_eq!(raw.completed, Some(true));
        }
        "pair-second-close-refused" => {
            assert_eq!(outcome.state, PreparedPairState::Incomplete);
            let member = outcome.raw.as_ref().unwrap();
            assert_eq!(member.result, Ok(2));
            assert_eq!(member.session.result(), Some(-3));
            assert_eq!(member.session.saved_path(), None);
            assert_eq!(member.session.resolved_path(), Some(raf.as_str()));
            assert!(matches!(member.session.last_completion(), Some(WorkerCompletion::Closed(reply)) if reply.status != 0));
            assert!(!member.session.registered() && member.session.handle().is_none());
            assert!(raw.advanced && raw.completed.is_none());
        }
        "pair-second-short-write" => {
            assert_eq!(outcome.state, PreparedPairState::Outstanding);
            let member = outcome.raw.as_ref().unwrap();
            assert_eq!(member.result, Err(SessionError::Machine(SaveSessionError::Worker(SectorSaveError::ReleaseUnavailable))));
            assert_eq!(member.session.saved_path(), None);
            assert_eq!(member.session.resolved_path(), Some(raf.as_str()));
            assert!(matches!(member.session.last_completion(), Some(WorkerCompletion::Written(reply)) if reply.status != 0 && reply.value == 512));
            assert!(member.session.registered() && member.session.handle().is_some());
            assert_eq!(raw.completed, None);
            assert_eq!(owner.select(), Err(NumberingError::OutstandingSave));
        }
        "pair-first-bypass" | "pair-first-interrupted" => {}
        _ => panic!("pair fixture case"),
    }
    if outcome.state != PreparedPairState::Outstanding {
        let next = owner.select().unwrap();
        assert_eq!(next.pair(), if op == "pair-first-bypass" { pair } else { NumberPair { directory: pair.directory, file: pair.file + 1 } });
    }
    drop(owner);
    if outcome.state == PreparedPairState::Outstanding {
        let handle = outcome.raw.as_ref().unwrap().session.handle().unwrap();
        assert_eq!(worker.stat(handle).unwrap().position, 512);
        let mut reopened = NumberedSaveOwner::new(&mut worker, profile, FrameNumber::Continuous);
        assert_eq!(reopened.select(), Err(NumberingError::OutstandingSave));
        assert_eq!(reopened.apply_configuration(FrameNumber::Renew), Err(NumberingError::OutstandingSave));
        println!("pair second write transferred=512; first written close retained, RAW unresolved; new same-worker facade refuses allocation/configuration");
    }
    let catalog = worker.catalog();
    let primary_entry = catalog.resolve(&MediaPath::parse(&jpg).unwrap());
    if primary_written { assert_eq!(primary_entry.unwrap().size.0, primary_bytes.len() as u64); }
    else { assert_eq!(primary_entry, Err(CatalogError::NotFound)); }
    let raw_entry = catalog.resolve(&MediaPath::parse(&raf).unwrap());
    match op {
        "pair-complete" => assert_eq!(raw_entry.unwrap().size.0, raw_bytes.len() as u64),
        "pair-second-short-write" | "pair-second-close-refused" => assert!(raw_entry.is_ok()),
        _ => assert_eq!(raw_entry, Err(CatalogError::NotFound)),
    }
    println!("{op}: state={:?}; primary admissions={}; raw admissions={}; primary saved={}; raw saved={}",
        outcome.state, primary.admission_attempts, raw.admission_attempts, outcome.primary.session.saved_path().is_some(),
        outcome.raw.as_ref().is_some_and(|member| member.session.saved_path().is_some()));
}

fn pair_fixture(args: &[String]) {
    assert_eq!(args.len(), 11);
    assert_eq!((&*args[5], &*args[6]), ("CONT", "CONT"));
    let op = args[0].as_str();
    let mut image = fs::read(&args[1]).unwrap();
    let raw = fs::read(&args[3]).unwrap();
    let primary = fs::read(&args[4]).unwrap();
    assert!(raw.len() >= 1024 && primary.len() >= 1024);
    assert_ne!(raw[..512], primary[..512]);
    let pair = NumberPair { directory: args[9].parse().unwrap(), file: args[10].parse().unwrap() };
    let sectors = SectorCount(u32::try_from(image.len() / 512).unwrap());
    with_retained_header(&args[7], false, |backing, initial| {
        let mut observations = Vec::new();
        {
            let mut profile = HeaderNumberProfile::new(backing, |field, outcome| observations.push((field, outcome)));
            let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
            if matches!(op, "pair-second-short-write" | "pair-second-close-refused") {
                let short_write = op == "pair-second-short-write";
                let mut volume = FailingVolume { medium: volume, first_data: &raw[..512],
                    fail_write: short_write.then_some(&raw[512..1024]), seen_first: false, fail_flush: !short_write, refused: false };
                pair_on_volume(&mut volume, sectors, &mut profile, op, pair, &primary, &raw);
                assert!(volume.refused);
            } else {
                pair_on_volume(&mut volume, sectors, &mut profile, op, pair, &primary, &raw);
            }
        }
        let fields: Vec<_> = observations.iter().map(|(field, _)| *field).collect();
        let retained = if op == "pair-first-bypass" {
            assert!(fields.is_empty());
            checked_header(backing, &initial, NumberPair { directory: u16::from_le_bytes([initial[2],initial[3]]),
                file: u16::from_le_bytes([initial[0],initial[1]]) }, false)
        } else {
            assert_eq!(fields, [NumberField::Directory(pair.directory), NumberField::File(pair.file)]);
            assert!(observations.iter().all(|(_, outcome)| outcome.accepted()));
            checked_header(backing, &initial, pair, false)
        };
        write_header(&args[8], &retained);
        println!("{op}: actual close/profile operations={}; retained header and common pair verified", fields.len());
    });
    fs::OpenOptions::new().create_new(true).write(true).open(&args[2]).unwrap().write_all(&image).unwrap();
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert!(matches!(args.len(), 5 | 11));
    if args[0].starts_with("pair-") { pair_fixture(&args); return; }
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
