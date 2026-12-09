use super::*;
use crate::filesystem_catalog::{Drive, EntryName, MediaPath};
use crate::filesystem_format::{Cluster, FatKind, FormatClass, FormatError, Geometry, Layout, MetadataStatus, Sector, SectorCount, VolumeDescriptor, WriteState};
use crate::filesystem_runtime::HostVolume;
use crate::playback_browse::{BrowseError, Direction, PhotoSource, PlaybackBrowse, SelectedPhoto};
use core::cell::Cell;
use core::num::NonZeroU16;

fn jpeg(width: u16, height: u16) -> Vec<u8> {
    let mut output = vec![0xff, 0xd8, 0xff, 0xe0, 0, 7, b'J', b'F', b'I', b'F', 0,
        0xff, 0xc0, 0, 17, 8];
    output.extend_from_slice(&height.to_be_bytes());
    output.extend_from_slice(&width.to_be_bytes());
    output.extend_from_slice(&[3, 1, 0x21, 0, 2, 0x11, 1, 3, 0x11, 1, 0xff, 0xd9]);
    output
}
fn half(value: u16, big: bool) -> [u8; 2] { if big { value.to_be_bytes() } else { value.to_le_bytes() } }
fn word(value: u32, big: bool) -> [u8; 4] { if big { value.to_be_bytes() } else { value.to_le_bytes() } }
fn entry(output: &mut Vec<u8>, tag: u16, kind: u16, value: u32, big: bool) {
    output.extend_from_slice(&half(tag, big));
    output.extend_from_slice(&half(kind, big));
    output.extend_from_slice(&word(1, big));
    if kind == 3 { output.extend_from_slice(&half(value as u16, big)); output.extend_from_slice(&[0, 0]); }
    else { output.extend_from_slice(&word(value, big)); }
}
fn exif(big: bool) -> Vec<u8> {
    let thumbnail = jpeg(160, 120);
    let mut tiff = if big { b"MM\0*".to_vec() } else { b"II*\0".to_vec() };
    tiff.extend_from_slice(&word(8, big));
    tiff.extend_from_slice(&half(2, big));
    entry(&mut tiff, 0x112, 3, 6, big);
    entry(&mut tiff, 0x8769, 4, 68, big);
    tiff.extend_from_slice(&word(38, big));
    tiff.extend_from_slice(&half(2, big));
    entry(&mut tiff, 0x201, 4, 98, big);
    entry(&mut tiff, 0x202, 4, thumbnail.len() as u32, big);
    tiff.extend_from_slice(&word(0, big));
    tiff.extend_from_slice(&half(2, big));
    entry(&mut tiff, 0xa002, 4, 4896, big);
    entry(&mut tiff, 0xa003, 4, 3264, big);
    tiff.extend_from_slice(&word(0, big));
    tiff.extend_from_slice(&thumbnail);
    exif_jpeg(&tiff, (4896, 3264))
}

fn exif_jpeg(tiff: &[u8], dimensions: (u16, u16)) -> Vec<u8> {
    let mut image = vec![0xff, 0xd8, 0xff, 0xe1];
    image.extend_from_slice(&((tiff.len() + 8) as u16).to_be_bytes());
    image.extend_from_slice(b"Exif\0\0");
    image.extend_from_slice(tiff);
    image.extend_from_slice(&jpeg(dimensions.0, dimensions.1)[11..]);
    image
}

const MODIFIED: &[u8; 20] = b"2024:02:03 04:05:06\0";
const ORIGINAL: &[u8; 20] = b"2021:01:02 03:04:05\0";
const DIGITIZED: &[u8; 20] = b"2023:03:04 05:06:07\0";
const THUMBNAIL_DATE: &[u8; 20] = b"2025:06:07 08:09:10\0";

fn date_tiff(big: bool, modified: bool, original: bool) -> Vec<u8> {
    fn date_entry(output: &mut Vec<u8>, tag: u16, offset: u32, big: bool) {
        output.extend_from_slice(&half(tag, big));
        output.extend_from_slice(&half(2, big));
        output.extend_from_slice(&word(20, big));
        output.extend_from_slice(&word(offset, big));
    }
    let mut tiff = if big { b"MM\0*".to_vec() } else { b"II*\0".to_vec() };
    tiff.extend_from_slice(&word(8, big));
    tiff.extend_from_slice(&half(2, big));
    date_entry(&mut tiff, if modified { 0x132 } else { 0x131 }, 86, big);
    entry(&mut tiff, 0x8769, 4, 56, big);
    tiff.extend_from_slice(&word(38, big));
    tiff.extend_from_slice(&half(1, big));
    date_entry(&mut tiff, 0x132, 146, big);
    tiff.extend_from_slice(&word(0, big));
    tiff.extend_from_slice(&half(2, big));
    date_entry(&mut tiff, if original { 0x9003 } else { 0x9002 }, 106, big);
    date_entry(&mut tiff, 0x9004, 126, big);
    tiff.extend_from_slice(&word(0, big));
    assert_eq!(tiff.len(), 86);
    for data in [MODIFIED, ORIGINAL, DIGITIZED, THUMBNAIL_DATE] { tiff.extend_from_slice(data); }
    tiff
}

#[test]
fn exif_dates_keep_ifd0_and_exif_fields_distinct_from_thumbnail() {
    for big in [false, true] {
        for (modified, original) in [(true, true), (false, false)] {
            let image = exif_jpeg(&date_tiff(big, modified, original), (320, 240));
            let dates = parse(&image, MediaFormat::Jpeg).unwrap().exif_dates;
            assert_eq!(dates.modified.as_ref().map(ExifDate::as_str), modified.then_some("2024:02:03 04:05:06"));
            assert_eq!(dates.original.as_ref().map(ExifDate::as_str), original.then_some("2021:01:02 03:04:05"));
            assert_eq!(dates.digitized.unwrap().as_str(), "2023:03:04 05:06:07");
        }
    }
    assert_eq!(parse(&jpeg(320, 240), MediaFormat::Jpeg).unwrap().exif_dates, ExifDates::default());
}

#[test]
fn exif_date_malformed_and_out_of_segment_values_are_not_absent() {
    for big in [false, true] {
        let valid = date_tiff(big, true, true);
        let mut tiff = valid.clone();
        tiff[12..14].copy_from_slice(&half(3, big));
        assert_eq!(parse(&exif_jpeg(&tiff, (320, 240)), MediaFormat::Jpeg), Err(MediaError::Malformed));
        tiff = valid.clone();
        tiff[14..18].copy_from_slice(&word(19, big));
        assert_eq!(parse(&exif_jpeg(&tiff, (320, 240)), MediaFormat::Jpeg), Err(MediaError::Malformed));
        tiff = valid.clone();
        tiff[105] = b'X'; // DateTime's terminating NUL.
        assert_eq!(parse(&exif_jpeg(&tiff, (320, 240)), MediaFormat::Jpeg), Err(MediaError::Malformed));
        tiff = valid.clone();
        let outside = tiff.len() as u32;
        tiff[18..22].copy_from_slice(&word(outside, big));
        let mut image = exif_jpeg(&tiff, (320, 240));
        image.extend_from_slice(MODIFIED);
        assert_eq!(parse(&image, MediaFormat::Jpeg), Err(MediaError::Truncated));
        tiff = valid;
        tiff[86..105].copy_from_slice(b"    :  :     :  :  ");
        assert_eq!(parse(&exif_jpeg(&tiff, (320, 240)), MediaFormat::Jpeg).unwrap().exif_dates.modified.unwrap().as_str(),
            "    :  :     :  :  ");
    }
}

fn exposure_tiff(big: bool, present: [bool; 3]) -> Vec<u8> {
    let mut tiff = if big { b"MM\0*".to_vec() } else { b"II*\0".to_vec() };
    tiff.extend_from_slice(&word(8, big));
    tiff.extend_from_slice(&half(4, big));
    entry(&mut tiff, 0x829a, 5, 146, big);
    entry(&mut tiff, 0x829d, 5, 154, big);
    entry(&mut tiff, 0x8769, 4, 104, big);
    entry(&mut tiff, 0x8827, 3, 100, big);
    tiff.extend_from_slice(&word(62, big));
    tiff.extend_from_slice(&half(3, big));
    entry(&mut tiff, 0x829a, 5, 146, big);
    entry(&mut tiff, 0x829d, 5, 154, big);
    entry(&mut tiff, 0x8827, 3, 200, big);
    tiff.extend_from_slice(&word(0, big));
    tiff.extend_from_slice(&half(3, big));
    entry(&mut tiff, if present[0] { 0x829a } else { 0xc100 }, 5, 162, big);
    entry(&mut tiff, if present[1] { 0x829d } else { 0xc101 }, 5, 170, big);
    entry(&mut tiff, if present[2] { 0x8827 } else { 0xc102 }, 3, 1600, big);
    tiff.extend_from_slice(&word(0, big));
    assert_eq!(tiff.len(), 146);
    for value in [1, 2, 99, 10, 2, 250, 28, 10] { tiff.extend_from_slice(&word(value, big)); }
    tiff
}

#[test]
fn exif_exposure_keeps_exact_rationals_and_only_the_exif_ifd_fields() {
    let time = ExifRational { numerator: 2, denominator: 250 };
    let aperture = ExifRational { numerator: 28, denominator: 10 };
    for big in [false, true] {
        for present in [[true; 3], [false, true, true], [true, false, true], [true, true, false], [false; 3]] {
            let image = exif_jpeg(&exposure_tiff(big, present), (320, 240));
            let exposure = parse(&image, MediaFormat::Jpeg).unwrap().exif_exposure;
            assert_eq!(exposure, ExifExposure {
                exposure_time: present[0].then_some(time),
                f_number: present[1].then_some(aperture),
                iso: present[2].then_some(1600),
            });
        }
        let mut tiff = exposure_tiff(big, [true; 3]);
        tiff[162..166].copy_from_slice(&word(0, big));
        tiff[138..140].copy_from_slice(&half(u16::MAX, big));
        let exposure = parse(&exif_jpeg(&tiff, (320, 240)), MediaFormat::Jpeg).unwrap().exif_exposure;
        assert_eq!(exposure.exposure_time, Some(ExifRational { numerator: 0, denominator: 250 }));
        assert_eq!(exposure.iso, Some(u16::MAX));
    }
    assert_eq!(parse(&jpeg(320, 240), MediaFormat::Jpeg).unwrap().exif_exposure, ExifExposure::default());
}

#[test]
fn exif_exposure_malformed_values_are_distinct_from_absent() {
    for big in [false, true] {
        let valid = exposure_tiff(big, [true; 3]);
        for (at, wrong_type) in [(106, 10), (118, 4), (130, 4)] {
            let mut tiff = valid.clone();
            tiff[at + 2..at + 4].copy_from_slice(&half(wrong_type, big));
            assert_eq!(parse(&exif_jpeg(&tiff, (320, 240)), MediaFormat::Jpeg), Err(MediaError::Malformed));
            for count in [0, 2] {
                let mut tiff = valid.clone();
                tiff[at + 4..at + 8].copy_from_slice(&word(count, big));
                assert_eq!(parse(&exif_jpeg(&tiff, (320, 240)), MediaFormat::Jpeg), Err(MediaError::Malformed));
            }
        }
        for denominator in [166, 174] {
            let mut tiff = valid.clone();
            tiff[denominator..denominator + 4].fill(0);
            assert_eq!(parse(&exif_jpeg(&tiff, (320, 240)), MediaFormat::Jpeg), Err(MediaError::Malformed));
        }
        for rational in [114, 126] {
            for outside in [valid.len() as u32 - 4, valid.len() as u32] {
                let mut tiff = valid.clone();
                tiff[rational..rational + 4].copy_from_slice(&word(outside, big));
                let mut image = exif_jpeg(&tiff, (320, 240));
                image.extend_from_slice(&word(1, big));
                image.extend_from_slice(&word(60, big));
                assert_eq!(parse(&image, MediaFormat::Jpeg), Err(MediaError::Truncated));
            }
            let mut tiff = valid.clone();
            tiff[rational..rational + 4].copy_from_slice(&word(u32::MAX, big));
            assert_eq!(parse(&exif_jpeg(&tiff, (320, 240)), MediaFormat::Jpeg), Err(MediaError::SizeOverflow));
        }
    }
}

fn focus_note(value: u16) -> Vec<u8> {
    let mut note = b"FUJIFILM".to_vec();
    note.extend_from_slice(&12u32.to_le_bytes());
    note.extend_from_slice(&1u16.to_le_bytes());
    entry(&mut note, 0x1301, 3, u32::from(value), false);
    note.extend_from_slice(&0u32.to_le_bytes());
    note
}

// Independent synthetic EXIF directories; only the maker note uses fixed little endian.
fn maker_jpeg(big: bool, dimensions: (u16, u16), note: &[u8], declared_bytes: u32) -> Vec<u8> {
    let mut tiff = if big { b"MM\0*".to_vec() } else { b"II*\0".to_vec() };
    tiff.extend_from_slice(&word(8, big));
    tiff.extend_from_slice(&half(1, big));
    entry(&mut tiff, 0x8769, 4, 26, big);
    tiff.extend_from_slice(&word(0, big));
    tiff.extend_from_slice(&half(1, big));
    tiff.extend_from_slice(&half(0x927c, big));
    tiff.extend_from_slice(&half(7, big));
    tiff.extend_from_slice(&word(declared_bytes, big));
    tiff.extend_from_slice(&word(44, big));
    tiff.extend_from_slice(&word(0, big));
    tiff.extend_from_slice(note);
    exif_jpeg(&tiff, dimensions)
}

fn focus_jpeg(big: bool, dimensions: (u16, u16), value: u16) -> Vec<u8> {
    let note = focus_note(value);
    maker_jpeg(big, dimensions, &note, note.len() as u32)
}

#[test]
fn fuji_focus_warning_distinguishes_absent_known_and_unknown_values() {
    for big in [false, true] {
        for (raw, expected) in [(0, FocusWarning::Good), (1, FocusWarning::OutOfFocus),
            (0x1234, FocusWarning::Unknown(0x1234))] {
            let metadata = parse(&focus_jpeg(big, (4896, 3264), raw), MediaFormat::Jpeg).unwrap();
            assert_eq!(metadata.focus_warning, Some(expected));
        }
        let mut other_tag = focus_note(1);
        other_tag[14..16].copy_from_slice(&0x1300u16.to_le_bytes());
        assert_eq!(parse(&maker_jpeg(big, (4896, 3264), &other_tag, other_tag.len() as u32),
            MediaFormat::Jpeg).unwrap().focus_warning, None);
        let mut other_maker = focus_note(1);
        other_maker[..8].copy_from_slice(b"NOTFUJI!");
        assert_eq!(parse(&maker_jpeg(big, (4896, 3264), &other_maker, other_maker.len() as u32),
            MediaFormat::Jpeg).unwrap().focus_warning, None);
    }
    assert_eq!(parse(&exif(false), MediaFormat::Jpeg).unwrap().focus_warning, None);
}

#[test]
fn malformed_and_truncated_fuji_maker_notes_do_not_publish_focus_warnings() {
    let note = focus_note(1);
    for declared in [8, note.len() as u32 - 1, note.len() as u32 + 1] {
        assert_eq!(parse(&maker_jpeg(false, (4896, 3264), &note, declared), MediaFormat::Jpeg),
            Err(MediaError::Truncated));
    }
    let mut short_directory = note.clone();
    short_directory[12..14].copy_from_slice(&2u16.to_le_bytes());
    assert_eq!(parse(&maker_jpeg(false, (4896, 3264), &short_directory, short_directory.len() as u32),
        MediaFormat::Jpeg), Err(MediaError::Truncated));
    let mut bad_offset = note.clone();
    bad_offset[8..12].copy_from_slice(&8u32.to_le_bytes());
    assert_eq!(parse(&maker_jpeg(false, (4896, 3264), &bad_offset, bad_offset.len() as u32),
        MediaFormat::Jpeg), Err(MediaError::Malformed));
    let mut bad_type = note.clone();
    bad_type[16..18].copy_from_slice(&4u16.to_le_bytes());
    assert_eq!(parse(&maker_jpeg(false, (4896, 3264), &bad_type, bad_type.len() as u32),
        MediaFormat::Jpeg), Err(MediaError::Malformed));
    let mut bad_count = note;
    bad_count[18..22].copy_from_slice(&2u32.to_le_bytes());
    assert_eq!(parse(&maker_jpeg(false, (4896, 3264), &bad_count, bad_count.len() as u32),
        MediaFormat::Jpeg), Err(MediaError::Malformed));
}
#[test]
fn baseline_dimensions_and_absent_thumbnail_are_distinct() {
    let image = jpeg(640, 480);
    let metadata = parse(&image, MediaFormat::Jpeg).unwrap();
    assert_eq!((metadata.image_width, metadata.image_height), (640, 480));
    assert_eq!(metadata.thumbnail, None);
    assert_eq!(metadata.focus_warning, None);
    assert_eq!((metadata.primary_width, metadata.primary_height), (0, 0));
    assert_eq!(metadata.bit_depth, 24);
    assert_eq!(metadata.components, 6);
    let thumb = parse_thumbnail(&image).unwrap();
    assert_eq!((thumb.width, thumb.height, thumb.precision, thumb.components), (640, 480, 8, 3));
}
#[test]
fn both_tiff_orders_preserve_dimensions_orientation_and_thumbnail_bytes() {
    for big in [false, true] {
        let image = exif(big);
        let metadata = parse(&image, MediaFormat::ExifJpeg).unwrap();
        assert_eq!((metadata.primary_width, metadata.primary_height), (160, 120));
        assert_eq!((metadata.secondary_width, metadata.secondary_height), (4896, 3264));
        assert_eq!((metadata.image_width, metadata.image_height), (4896, 3264));
        assert_eq!(metadata.orientation, 6);
        let thumbnail = metadata.thumbnail.unwrap();
        assert_eq!(thumbnail.offset, 110);
        assert_eq!(&image[thumbnail.offset as usize..(thumbnail.offset + thumbnail.bytes) as usize], &jpeg(160, 120));
        assert_eq!((metadata.data_size, metadata.secondary_size), (110, jpeg(160, 120).len() as u32));
    }
}
#[test]
fn truncated_and_malformed_headers_never_publish_dimensions() {
    let image = jpeg(640, 480);
    for length in 0..image.len() - 2 { assert!(parse(&image[..length], MediaFormat::Jpeg).is_err()); }
    assert_eq!(parse(&jpeg(0, 480), MediaFormat::Jpeg), Err(MediaError::MissingDimensions));
    assert_eq!(parse(b"not a jpeg", MediaFormat::Jpeg), Err(MediaError::InvalidSignature));
    let mut invalid = image.clone(); invalid[4..6].fill(0);
    assert_eq!(parse(&invalid, MediaFormat::Jpeg), Err(MediaError::Malformed));
    let mut progressive = image; progressive[12] = 0xc2;
    assert_eq!(parse(&progressive, MediaFormat::Jpeg), Err(MediaError::UnsupportedFormat));
    let mut cycle = exif(false); cycle[12 + 30..12 + 34].copy_from_slice(&8u32.to_le_bytes());
    assert_eq!(parse(&cycle, MediaFormat::Jpeg), Err(MediaError::Malformed));
}
fn raf() -> Vec<u8> {
    let preview = exif(false);
    let mut output = vec![0; 0x90];
    output[..16].copy_from_slice(b"FUJIFILMCCD-RAW ");
    output[0x54..0x58].copy_from_slice(&0x90u32.to_be_bytes());
    output[0x58..0x5c].copy_from_slice(&(preview.len() as u32 + 10000).to_be_bytes());
    output.extend_from_slice(&preview);
    output
}
#[test]
fn raf_partial_input_retains_preview_and_thumbnail_file_offsets() {
    let image = raf();
    for format in [MediaFormat::Raf, MediaFormat::FujiRaf] {
        let metadata = parse(&image, format).unwrap();
        assert_eq!(metadata.thumbnail.unwrap().offset, 0x90 + 110);
        assert_eq!(metadata.embedded_image.unwrap().offset, 0x90);
        assert_eq!((metadata.secondary_width, metadata.secondary_height), (4896, 3264));
        assert_eq!(metadata.components, 3);
    }
    let mut invalid = image; invalid[0x54..0x58].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(parse(&invalid, MediaFormat::Raf), Err(MediaError::SizeOverflow));
}
fn atom(tag: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut output = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
    output.extend_from_slice(tag); output.extend_from_slice(payload); output
}
fn movie() -> Vec<u8> {
    let mut header = vec![0; 100];
    header[12..16].copy_from_slice(&1000u32.to_be_bytes());
    header[16..20].copy_from_slice(&2500u32.to_be_bytes());
    let mut sample = vec![0; 78];
    sample[24..26].copy_from_slice(&1920u16.to_be_bytes());
    sample[26..28].copy_from_slice(&1080u16.to_be_bytes());
    sample[74..76].copy_from_slice(&24u16.to_be_bytes());
    let mut description = vec![0, 0, 0, 0, 0, 0, 0, 1];
    description.extend_from_slice(&atom(b"avc1", &sample));
    let mut sizes = vec![0; 12];
    sizes[4..8].copy_from_slice(&1000u32.to_be_bytes());
    sizes[8..12].copy_from_slice(&60u32.to_be_bytes());
    let mut table = atom(b"stsd", &description); table.extend_from_slice(&atom(b"stsz", &sizes));
    let track = atom(b"trak", &atom(b"mdia", &atom(b"minf", &atom(b"stbl", &table))));
    let mut root = atom(b"mvhd", &header); root.extend_from_slice(&track);
    let mut output = atom(b"ftyp", b"qt  \0\0\0\0qt  "); output.extend_from_slice(&atom(b"moov", &root)); output
}
#[test]
fn movie_tracks_duration_and_sample_sizes_come_from_bytes() {
    let image = movie();
    let metadata = parse(&image, MediaFormat::Movie).unwrap();
    assert_eq!((metadata.image_width, metadata.image_height), (1920, 1080));
    assert_eq!((metadata.secondary_width, metadata.secondary_height), (1920, 1080));
    assert_eq!((metadata.duration, metadata.average_size), (1000, 2));
    assert_eq!(metadata.bit_depth, 24);
    assert_eq!(metadata.stream_flags, 240000);
    assert_eq!(metadata.thumbnail, None);
    let mut malformed = image; malformed[..4].copy_from_slice(&4u32.to_be_bytes());
    assert_eq!(parse(&malformed, MediaFormat::Movie), Err(MediaError::Malformed));
}
#[test]
fn mvtg_metadata_uses_its_tiff_relative_thumbnail() {
    let image = exif(false);
    let tiff = &image[12..12 + 98 + jpeg(160, 120).len()];
    let mut payload = vec![0; 8];
    payload.extend_from_slice(&((tiff.len() - 8 + 4) as u32).to_le_bytes());
    payload.extend_from_slice(&1u32.to_le_bytes());
    let mut bare = tiff[8..].to_vec();
    bare[22..26].copy_from_slice(&60u32.to_le_bytes());
    bare[26..30].copy_from_slice(&30u32.to_le_bytes());
    bare[40..44].copy_from_slice(&90u32.to_le_bytes());
    payload.extend_from_slice(&bare);
    let metadata = parse(&atom(b"MVTG", &payload), MediaFormat::Movie).unwrap();
    assert_eq!((metadata.image_width, metadata.image_height), (4896, 3264));
    assert_eq!((metadata.primary_width, metadata.primary_height), (160, 120));
    assert_eq!(metadata.thumbnail.unwrap().offset, 114);
}

fn photo_card(entries: &[(&[u8; 11], &[u8])]) -> (Layout, Vec<u8>) {
    let volume = VolumeDescriptor { sectors: SectorCount(8192), geometry: Geometry {
        cylinders: 16, heads: NonZeroU16::new(4).unwrap(), sectors_per_track: NonZeroU16::new(32).unwrap() },
        format: FormatClass::Capacity, write_state: WriteState(0), metadata_status: MetadataStatus(0),
        sector_bytes: 512, layout: None, next_free: Cluster(2), free_count: 0 };
    let mut layout = Layout::select(&volume).unwrap();
    layout.kind = FatKind::Fat16; layout.partition = Sector(0); layout.volume_sectors = SectorCount(1024);
    layout.cluster_sectors = 1; layout.fat_start = Sector(1); layout.fat_sectors = SectorCount(4);
    layout.data_start = Sector(10); layout.root = Cluster(9); layout.root_entries = 16; layout.clusters = 400;
    let mut image = vec![0; 1024 * 512];
    for (index, (name, bytes)) in entries.iter().enumerate() {
        assert!(bytes.len() <= 512);
        let cluster = 5 + index;
        for start in [512, 5 * 512] {
            let at = start + cluster * 2;
            image[at..at + 2].copy_from_slice(&0xffffu16.to_le_bytes());
        }
        let offset = 9 * 512 + index * 32;
        let directory = &mut image[offset..offset + 32];
        directory[..11].copy_from_slice(*name);
        directory[11] = 0x20;
        directory[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
        directory[28..32].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        let data = (10 + cluster - 2) * 512;
        image[data..data + bytes.len()].copy_from_slice(bytes);
    }
    (layout, image)
}

#[test]
fn canonical_sector_file_caller_matches_byte_parser() {
    let bytes = exif(false);
    let (layout, mut image) = photo_card(&[(b"PHOTO   JPG", &bytes)]);
    let mut io = HostVolume::adopt(&mut image, 512).unwrap();
    let mut catalog = Catalog::new(&mut io, layout, Drive::parse(b'A').unwrap()).unwrap();
    let entry = catalog.resolve(&MediaPath::parse("A:/PHOTO.JPG").unwrap()).unwrap();
    let mut files = FileCpu::new(layout, None).unwrap();
    assert_eq!(metadata(&mut files, &mut catalog, entry, MediaFormat::Jpeg, &mut [0; 32]), parse(&bytes, MediaFormat::Jpeg));
    assert_eq!(metadata(&mut files, &mut catalog, entry, MediaFormat::Jpeg, &mut [0; 31]), Err(MediaError::ScratchTooSmall));
}

fn assert_source<I: SectorIo>(photo: &mut SelectedPhoto<'_, I>, source: PhotoSource, expected: &[u8]) {
    let mut reader = photo.open_source(source).unwrap();
    let mut output = [0xcc; 256];
    assert_eq!(reader.read(&mut output[..7]), Ok(7));
    assert_eq!(reader.read(&mut output[7..]), Ok(expected.len() - 7));
    assert_eq!(&output[..expected.len()], expected);
    assert!(output[expected.len()..].iter().all(|byte| *byte == 0xcc));
    assert_eq!(reader.read(&mut [0]), Err(FileError::EndOfFile));
    reader.close().unwrap();
}

#[test]
fn playback_selected_headers_and_source_bytes_follow_large_and_medium_frames() {
    let large = exif(false);
    let preview = jpeg(160, 120);
    let medium = jpeg(3456, 2304);
    let (layout, mut image) = photo_card(&[(b"LARGE   JPG", &large), (b"MEDIUM  JPG", &medium)]);
    let original = image.clone();
    {
        let drive = Drive::parse(b'A').unwrap();
        let mut io = HostVolume::adopt(&mut image, 512).unwrap();
        let mut catalog = Catalog::new(&mut io, layout, drive).unwrap();
        let mut files = FileCpu::new(layout, None).unwrap();
        let large_name = EntryName::parse("LARGE.JPG").unwrap();
        let medium_name = EntryName::parse("MEDIUM.JPG").unwrap();
        let mut browse = PlaybackBrowse::open(&mut catalog, MediaPath::root(drive), Some(&large_name)).unwrap();
        let mut scratch = [0; 32];
        {
            let mut photo = browse.inspect_current(&mut catalog, &mut files, &mut scratch).unwrap();
            assert_eq!(photo.entry().name, large_name);
            let info = photo.information();
            assert_eq!((info.image_width, info.image_height), (4896, 3264));
            assert_eq!((info.primary_width, info.primary_height), (160, 120));
            assert_eq!(info.orientation, 6);
            assert_eq!(info.thumbnail, Some(ThumbRange { offset: 110, bytes: preview.len() as u32 }));
            assert_source(&mut photo, PhotoSource::Preview, &preview);
            assert_source(&mut photo, PhotoSource::Full, &large);
        }
        browse.step(&mut catalog, Direction::Next).unwrap().unwrap();
        {
            let mut photo = browse.inspect_current(&mut catalog, &mut files, &mut scratch).unwrap();
            assert_eq!(photo.entry().name, medium_name);
            let info = photo.information();
            assert_eq!((info.image_width, info.image_height), (3456, 2304));
            assert_eq!(info.thumbnail, None);
            assert!(matches!(photo.open_source(PhotoSource::Preview), Err(BrowseError::PreviewUnavailable)));
            assert_source(&mut photo, PhotoSource::Full, &medium);
        }
        browse.select(&mut catalog, &large_name).unwrap();
        let mut photo = browse.inspect_current(&mut catalog, &mut files, &mut scratch).unwrap();
        assert_source(&mut photo, PhotoSource::Preview, &preview);
    }
    assert_eq!(image, original);
}

#[test]
fn playback_focus_warning_follows_selected_photo_information() {
    let good = focus_jpeg(false, (4896, 3264), 0);
    let out_of_focus = focus_jpeg(true, (3456, 2304), 1);
    let unknown = focus_jpeg(false, (4896, 3264), 7);
    let absent = jpeg(3456, 2304);
    let (layout, mut image) = photo_card(&[
        (b"GOOD    JPG", &good),
        (b"UNFOCUS JPG", &out_of_focus),
        (b"UNKNOWN JPG", &unknown),
        (b"ABSENT  JPG", &absent),
    ]);
    let drive = Drive::parse(b'A').unwrap();
    let mut io = HostVolume::adopt(&mut image, 512).unwrap();
    let mut catalog = Catalog::new(&mut io, layout, drive).unwrap();
    let mut files = FileCpu::new(layout, None).unwrap();
    let good_name = EntryName::parse("GOOD.JPG").unwrap();
    let mut browse = PlaybackBrowse::open(&mut catalog, MediaPath::root(drive), Some(&good_name)).unwrap();
    let mut scratch = [0; 32];
    for (name, expected) in [
        ("GOOD.JPG", Some(FocusWarning::Good)),
        ("UNFOCUS.JPG", Some(FocusWarning::OutOfFocus)),
        ("UNKNOWN.JPG", Some(FocusWarning::Unknown(7))),
        ("ABSENT.JPG", None),
    ] {
        let photo = browse.inspect_current(&mut catalog, &mut files, &mut scratch).unwrap();
        assert_eq!(photo.entry().name, EntryName::parse(name).unwrap());
        assert_eq!(photo.information().focus_warning, expected);
        drop(photo);
        if name != "ABSENT.JPG" { browse.step(&mut catalog, Direction::Next).unwrap().unwrap(); }
    }
    browse.select(&mut catalog, &good_name).unwrap();
    assert_eq!(browse.inspect_current(&mut catalog, &mut files, &mut scratch).unwrap().information().focus_warning,
        Some(FocusWarning::Good));
}

struct ReadFaultVolume<'a, 'f> {
    inner: HostVolume<'a>,
    read_failure: &'f Cell<Option<Sector>>,
    flush_failure: &'f Cell<bool>,
    flushes: &'f Cell<u32>,
    accesses: &'f Cell<[u32; 2]>,
}

impl SectorIo for ReadFaultVolume<'_, '_> {
    fn sector_bytes(&self) -> u16 { self.inner.sector_bytes() }
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        let [reads, writes] = self.accesses.get();
        self.accesses.set([reads + 1, writes]);
        if self.read_failure.get() == Some(sector) { return Err(FormatError::Device(3)); }
        self.inner.read(sector, output)
    }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        let [reads, writes] = self.accesses.get();
        self.accesses.set([reads, writes + 1]);
        self.inner.write(sector, bytes)
    }
    fn flush(&mut self) -> Result<(), FormatError> {
        self.flushes.set(self.flushes.get() + 1);
        if self.flush_failure.get() { return Err(FormatError::Flush); }
        self.inner.flush()
    }
}

#[test]
fn playback_metadata_and_preview_failures_keep_selection_and_release_shared_handles() {
    let large = exif(false);
    let mut malformed = jpeg(3456, 2304);
    malformed[4..6].fill(0);
    let medium = jpeg(3456, 2304);
    let mut invalid_preview = large.clone();
    invalid_preview[60..64].copy_from_slice(&999u32.to_le_bytes());
    let note = focus_note(1);
    let short_note = maker_jpeg(false, (4896, 3264), &note, note.len() as u32 - 1);
    let mut bad_note = note.clone();
    bad_note[16..18].copy_from_slice(&4u16.to_le_bytes());
    let bad_note = maker_jpeg(false, (4896, 3264), &bad_note, bad_note.len() as u32);
    let (layout, mut image) = photo_card(&[
        (b"LARGE   JPG", &large),
        (b"BAD     JPG", &malformed),
        (b"SHORT   JPG", &medium[..20]),
        (b"THUMBERRJPG", &invalid_preview),
        (b"BADNOTE JPG", &bad_note),
        (b"SHORTMK JPG", &short_note),
    ]);
    let original = image.clone();
    {
        let read_failure = Cell::new(None);
        let flush_failure = Cell::new(false);
        let mut io = ReadFaultVolume { inner: HostVolume::adopt(&mut image, 512).unwrap(),
            read_failure: &read_failure, flush_failure: &flush_failure, flushes: &Cell::new(0), accesses: &Cell::new([0; 2]) };
        let drive = Drive::parse(b'A').unwrap();
        let mut catalog = Catalog::new(&mut io, layout, drive).unwrap();
        let mut files = FileCpu::new(layout, None).unwrap();
        let large_name = EntryName::parse("LARGE.JPG").unwrap();
        let mut browse = PlaybackBrowse::open(&mut catalog, MediaPath::root(drive), Some(&large_name)).unwrap();
        let mut scratch = [0; 32];
        for (name, error) in [("BAD.JPG", MediaError::Malformed), ("SHORT.JPG", MediaError::Truncated),
            ("THUMBERR.JPG", MediaError::Truncated), ("BADNOTE.JPG", MediaError::Malformed),
            ("SHORTMK.JPG", MediaError::Truncated)] {
            let selected = browse.select(&mut catalog, &EntryName::parse(name).unwrap()).unwrap();
            assert!(matches!(browse.inspect_current(&mut catalog, &mut files, &mut scratch), Err(BrowseError::Media(found)) if found == error));
            assert_eq!(browse.current(&mut catalog).unwrap(), Some(selected));
        }
        let selected = browse.select(&mut catalog, &large_name).unwrap();
        assert!(matches!(browse.inspect_current(&mut catalog, &mut files, &mut scratch[..31]), Err(BrowseError::Media(MediaError::ScratchTooSmall))));
        read_failure.set(Some(Sector(13)));
        assert!(matches!(browse.inspect_current(&mut catalog, &mut files, &mut scratch), Err(BrowseError::Media(MediaError::File(FileError::Read)))));
        assert_eq!(browse.current(&mut catalog).unwrap(), Some(selected));
        read_failure.set(None);
        flush_failure.set(true);
        assert!(matches!(browse.inspect_current(&mut catalog, &mut files, &mut scratch), Err(BrowseError::Media(MediaError::File(FileError::Flush)))));
        assert_eq!(browse.current(&mut catalog).unwrap(), Some(selected));
        flush_failure.set(false);
        {
            let mut photo = browse.inspect_current(&mut catalog, &mut files, &mut scratch).unwrap();
            let mut reader = photo.open_source(PhotoSource::Preview).unwrap();
            read_failure.set(Some(Sector(13)));
            let mut output = [0; 256];
            assert_eq!(reader.read(&mut output), Err(FileError::Read));
            read_failure.set(None);
            let expected = jpeg(160, 120);
            assert_eq!(reader.read(&mut output), Ok(expected.len()));
            assert_eq!(&output[..expected.len()], &expected);
            assert_eq!(reader.read(&mut [0]), Err(FileError::EndOfFile));
            flush_failure.set(true);
            assert_eq!(reader.close(), Err(FileError::Flush));
            flush_failure.set(false);
        }
        assert_eq!(browse.current(&mut catalog).unwrap(), Some(selected));
        let handles: Vec<_> = (0..16).map(|_| files.open(catalog.io(), selected, OpenMode::Read).unwrap()).collect();
        assert_eq!(files.open(catalog.io(), selected, OpenMode::Read), Err(FileError::TooManyOpenFiles));
        for handle in handles { files.close(catalog.io(), handle).unwrap(); }
    }
    assert_eq!(image, original);
}

#[test]
fn abandoning_selected_source_releases_only_its_reader_without_provider_io() {
    let large = exif(false);
    let sibling = jpeg(3456, 2304);
    let (layout, mut image) = photo_card(&[(b"LARGE   JPG", &large), (b"MEDIUM  JPG", &sibling)]);
    let original = image.clone();
    let read_failure = Cell::new(None);
    let flush_failure = Cell::new(false);
    let flushes = Cell::new(0);
    let accesses = Cell::new([0; 2]);
    {
        let drive = Drive::parse(b'A').unwrap();
        let mut io = ReadFaultVolume { inner: HostVolume::adopt(&mut image, 512).unwrap(),
            read_failure: &read_failure, flush_failure: &flush_failure, flushes: &flushes, accesses: &accesses };
        let mut catalog = Catalog::new(&mut io, layout, drive).unwrap();
        let mut files = FileCpu::new(layout, None).unwrap();
        let entry = catalog.resolve(&MediaPath::parse("A:/MEDIUM.JPG").unwrap()).unwrap();
        let sibling_handle = files.open(catalog.io(), entry, OpenMode::Read).unwrap();
        let name = EntryName::parse("LARGE.JPG").unwrap();
        let browse = PlaybackBrowse::open(&mut catalog, MediaPath::root(drive), Some(&name)).unwrap();
        let mut photo = browse.inspect_current(&mut catalog, &mut files, &mut [0; 32]).unwrap();
        flush_failure.set(true);
        // More attempts than the file table can hold if any abandoned reader leaks.
        for attempt in 0..17 {
            let source = if attempt % 2 == 0 { PhotoSource::Full } else { PhotoSource::Preview };
            let mut reader = photo.open_source(source).unwrap();
            assert_eq!(reader.read(&mut [0; 7]), Ok(7));
            let before = (accesses.get(), flushes.get());
            drop(reader);
            assert_eq!((accesses.get(), flushes.get()), before);
        }
        // Explicit close still exposes the provider failure and consumes the handle once.
        let mut reader = photo.open_source(PhotoSource::Full).unwrap();
        assert_eq!(reader.read(&mut [0; 7]), Ok(7));
        let before = (accesses.get(), flushes.get());
        assert_eq!(reader.close(), Err(FileError::Flush));
        assert_eq!((accesses.get(), flushes.get()), (before.0, before.1 + 1));
        drop(photo);
        flush_failure.set(false);
        let mut actual = [0; 7];
        assert_eq!(files.read(catalog.io(), sibling_handle, &mut actual), Ok(actual.len()));
        assert_eq!(actual, sibling[..actual.len()]);
        files.close(catalog.io(), sibling_handle).unwrap();
        let handles: Vec<_> = (0..16).map(|_| files.open(catalog.io(), entry, OpenMode::Read).unwrap()).collect();
        assert_eq!(files.open(catalog.io(), entry, OpenMode::Read), Err(FileError::TooManyOpenFiles));
        for handle in handles { files.close(catalog.io(), handle).unwrap(); }
    }
    assert_eq!(image, original);
}

#[test]
fn selected_receipt_consumer_bounds_bytes_and_retires_reader_on_every_outcome() {
    use crate::filesystem_worker::{completion::{translate, RawStatus}, PlaybackDispatchOwner, SectorFileWorker};
    use crate::playback_browse::{MountedPhotoPlayback, PhotoReadOperation};
    let large = exif(false);
    let preview = jpeg(160, 120);
    let sibling = jpeg(3456, 2304);
    let (layout, mut image) = photo_card(&[(b"FRAME   JPG", &large), (b"FRAME   RAF", &sibling),
        (b"SHORT   JPG", &sibling[..20])]);
    let original = image.clone();
    let read_failure = Cell::new(None);
    let flush_failure = Cell::new(false);
    let flushes = Cell::new(0);
    {
        let drive = Drive::parse(b'A').unwrap();
        let mut io = ReadFaultVolume { inner: HostVolume::adopt(&mut image, 512).unwrap(),
            read_failure: &read_failure, flush_failure: &flush_failure, flushes: &flushes, accesses: &Cell::new([0; 2]) };
        let catalog = Catalog::new(&mut io, layout, drive).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        let frame = EntryName::parse("FRAME.JPG").unwrap();
        let sibling = MediaPath::parse("A:/FRAME.RAF").unwrap();
        let handles = {
            let (catalog, files) = worker.file_context();
            let entry = catalog.resolve(&sibling).unwrap();
            (0..15).map(|_| files.open(catalog.io(), entry, OpenMode::Read).unwrap()).collect::<Vec<_>>()
        };
        let issuer = PlaybackDispatchOwner::new();
        let mut scratch = [0xcc; 64];
        let ptr = scratch.as_ptr();
        let mut play = MountedPhotoPlayback::open(&mut worker, MediaPath::root(drive), Some(&frame)).unwrap();
        let entry = play.current().unwrap().unwrap();
        let mut output = Vec::new();
        let consumed = play.consume_current(&issuer, PhotoSource::Preview, &mut scratch, |_| true, |bytes| {
            assert_eq!(bytes.as_ptr(), ptr);
            output.extend_from_slice(bytes);
        }).unwrap();
        assert_eq!(consumed.entry, entry);
        assert_eq!(consumed.information, parse(&large, MediaFormat::Jpeg).unwrap());
        assert_eq!(consumed.bytes as usize, preview.len());
        assert_eq!(output, preview);
        assert_eq!(flushes.get(), 1);

        let cancelled = Err(BrowseError::Media(MediaError::Playback(PlaybackReadError::Cancelled)));
        output.clear();
        assert_eq!(play.consume_current(&issuer, PhotoSource::Full, &mut scratch,
            |op| op != PhotoReadOperation::Open, |_| panic!("cancelled open cannot stream")), cancelled);
        assert_eq!(flushes.get(), 1);
        // Refuse a pending read; cleanup failure cannot overwrite the primary failure.
        flush_failure.set(true);
        assert_eq!(play.consume_current(&issuer, PhotoSource::Full, &mut scratch,
            |op| op != PhotoReadOperation::Read, |_| panic!("cancelled read cannot stream")), cancelled);
        assert_eq!(flushes.get(), 2);
        flush_failure.set(false);

        // A real failure in a dispatched read reports its count and translated status.
        read_failure.set(Some(Sector(13)));
        assert_eq!(play.consume_current(&issuer, PhotoSource::Full, &mut scratch, |_| true,
            |_| panic!("failed read cannot stream")), Err(BrowseError::Media(MediaError::Playback(
                PlaybackReadError::Status { status: Ok(translate(RawStatus(FileError::Read.status()))), read_count: Some(0) }))));
        assert_eq!(flushes.get(), 3);
        read_failure.set(None);
        let streamed = Cell::new(false);
        assert_eq!(play.consume_current(&issuer, PhotoSource::Full, &mut scratch,
            |op| op != PhotoReadOperation::Read || !streamed.get(), |bytes| {
                output.extend_from_slice(bytes);
                streamed.set(true);
            }), cancelled);
        assert_eq!(output, large[..64]);
        assert_eq!(flushes.get(), 4);
        output.clear();

        play.select(&EntryName::parse("SHORT.JPG").unwrap()).unwrap();
        assert_eq!(play.consume_current(&issuer, PhotoSource::Full, &mut scratch, |_| true,
            |_| panic!("truncated file cannot stream")), Err(BrowseError::Media(MediaError::Truncated)));
        assert_eq!(flushes.get(), 5);
        play.select(&frame).unwrap();
        flush_failure.set(true);
        assert_eq!(play.consume_current(&issuer, PhotoSource::Full, &mut scratch, |_| true,
            |bytes| output.extend_from_slice(bytes)), Err(BrowseError::Media(MediaError::Playback(
                PlaybackReadError::Status { status: Ok(translate(RawStatus(FileError::Flush.status()))), read_count: None }))));
        assert_eq!(output, large);
        assert_eq!(flushes.get(), 6);
        flush_failure.set(false);
        assert_eq!(play.current().unwrap(), Some(entry));
        drop(play);

        // Exactly one slot remained throughout the above calls, including faults.
        let (catalog, files) = worker.file_context();
        let sibling = catalog.resolve(&sibling).unwrap();
        let remaining = files.open(catalog.io(), sibling, OpenMode::Read).unwrap();
        let before = flushes.get();
        let mut play = MountedPhotoPlayback::open(&mut worker, MediaPath::root(drive), Some(&frame)).unwrap();
        assert_eq!(play.consume_current(&issuer, PhotoSource::Full, &mut scratch, |_| true,
            |_| panic!("refused open cannot stream")), Err(BrowseError::Media(MediaError::Playback(
                PlaybackReadError::Status { status: Ok(translate(RawStatus(FileError::TooManyOpenFiles.status()))), read_count: None }))));
        assert_eq!(flushes.get(), before);
        drop(play);
        let (catalog, files) = worker.file_context();
        for handle in handles.into_iter().chain([remaining]) {
            assert_eq!(files.stat(handle).unwrap().position, 0);
            files.close(catalog.io(), handle).unwrap();
        }
    }
    assert_eq!(image, original);
}
