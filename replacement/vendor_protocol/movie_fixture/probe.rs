//! Regular host image consumer; selected movie source bytes and software-decoded frames.
use xm1_selected_movie as decoder;
use std::{fs, path::Path};
use xm1_vendor_protocol::{
    filesystem_catalog::{Catalog, CatalogError, Drive, EntryName, MediaPath},
    filesystem_file_cpu::{FileCpu, FileError},
    filesystem_format::SectorCount,
    filesystem_mount::mount_fat16,
    filesystem_runtime::HostVolume,
    filesystem_worker::SectorFileWorker,
    media_parser::{MediaError, MediaFormat},
    media_parser::movie::{DecodedMovieRaster, MovieCodec, MovieColourPolicy},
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
    oracle: [String; 2],
    frames: Vec<u8>,
    pcm: Vec<u8>,
    avcc: Vec<u8>,
}
impl Movie {
    fn from_args(args: &[String]) -> Self {
        Self {
            name: name(Path::new(&args[0]).file_name().unwrap().to_str().unwrap()),
            bytes: read_file(&args[0]),
            width: args[1].parse().unwrap(), height: args[2].parse().unwrap(),
            rate: args[3].parse().unwrap(), channels: args[4].parse().unwrap(),
            oracle: [".video", ".audio"].map(|suffix| fs::read_to_string(format!("{}{suffix}", args[0])).unwrap()),
            frames: read_file(&format!("{}.yuv", args[0])),
            pcm: read_file(&format!("{}.pcm", args[0])),
            avcc: fs::read_to_string(format!("{}.avcc", args[0])).unwrap().lines().filter_map(|line| {
                let (_, dump) = line.split_once(": ")?;
                let (hex, _) = dump.split_once("  ")?;
                Some(hex.split_whitespace().flat_map(|group| group.as_bytes().chunks_exact(2))
                    .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()).collect::<Vec<_>>())
            }).flatten().collect(),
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
    let mut packets = selected.open_packets().unwrap();
    let mut output = [0; 65536];
    for (track, oracle) in packets.tracks().into_iter().zip(&movie.oracle) {
        let mut lines = oracle.lines();
        let timescale: u32 = lines.next().unwrap().strip_prefix("1/").unwrap().parse().unwrap();
        let id = u32::from_str_radix(lines.next().unwrap().strip_prefix("0x").unwrap(), 16).unwrap();
        assert_eq!((track.id, track.timescale), (id, timescale));
        assert_eq!(packets.next(track.codec, &mut []), Err(MediaError::ScratchTooSmall));
        let mut first = None;
        let mut second = None;
        let mut sizes = Vec::new();
        let mut durations = Vec::new();
        let mut keys = Vec::new();
        for (ordinal, line) in lines.enumerate() {
            let fields: Vec<_> = line.split(',').collect();
            let value = |i: usize| fields[i].parse::<u64>().unwrap();
            let packet = packets.next(track.codec, &mut output).unwrap().unwrap();
            assert_eq!((packet.pts, packet.dts, packet.duration, u64::from(packet.size), u64::from(packet.offset), packet.keyframe),
                (value(0), value(1), value(2), value(3), value(4), fields[5].starts_with('K')));
            assert_eq!(packet.track, track);
            let start = packet.offset as usize;
            assert_eq!(&output[..packet.size as usize], &movie.bytes[start..start + packet.size as usize]);
            first.get_or_insert(packet);
            if ordinal == 1 { second = Some(packet); }
            sizes.push(packet.size);
            durations.push(packet.duration);
            keys.push(packet.keyframe);
        }
        assert!(sizes.len() > 2 && sizes.iter().any(|size| *size != sizes[0]));
        assert!(durations.iter().any(|duration| *duration != durations[0]));
        if track.codec == MovieCodec::H264 {
            assert!(keys.contains(&true) && keys.contains(&false));
        }
        assert_eq!(packets.next(track.codec, &mut output).unwrap(), None);
        assert!(!packets.seek_packet(track.codec, sizes.len() as u32).unwrap());
        assert_eq!(packets.next(track.codec, &mut output).unwrap(), None);
        assert!(packets.seek_packet(track.codec, 1).unwrap());
        assert!(!packets.seek_packet(track.codec, u32::MAX).unwrap());
        assert_eq!(packets.next(track.codec, &mut output).unwrap(), second);
        let second = second.unwrap();
        assert_eq!(&output[..second.size as usize],
            &movie.bytes[second.offset as usize..(second.offset + second.size) as usize]);
        assert!(packets.seek_packet(track.codec, 0).unwrap());
        assert_eq!(packets.next(track.codec, &mut output).unwrap(), first);
        let first = first.unwrap();
        assert_eq!(&output[..first.size as usize],
            &movie.bytes[first.offset as usize..(first.offset + first.size) as usize]);
        println!("{label}: {:?} {} independently verified packets", track.codec, sizes.len());
    }
    assert_eq!(packets.next(MovieCodec::H264, &mut []).unwrap_err(), MediaError::ScratchTooSmall);
    assert_eq!(packets.pcm_channels(), movie.channels);
    let description = packets.avc_description();
    assert_eq!((u32::from(description.width), u32::from(description.height)), (movie.width, movie.height));
    assert_eq!(description.configuration_bytes as usize, movie.avcc.len());
    assert_eq!(packets.avc_configuration(&mut []), Err(MediaError::ScratchTooSmall));
    assert_eq!(packets.avc_configuration(&mut [0; 4096]).unwrap(), movie.avcc);
    let area = (movie.width * movie.height) as usize;
    let stride = area * 3 / 2;
    let mut count = 0;
    let mut timeline = movie.oracle[0].lines().skip(2);
    decoder::decode(&mut packets, |decoded| {
        assert_eq!(decoded.ordinal as usize, count);
        let fields: Vec<_> = timeline.next().unwrap().split(',').collect();
        assert_eq!(decoded.packet.pts, fields[0].parse::<u64>().unwrap());
        assert_eq!(decoded.packet.dts, fields[1].parse::<u64>().unwrap());
        assert_eq!(decoded.packet.duration, fields[2].parse::<u64>().unwrap());
        let expected = &movie.frames[count * stride..(count + 1) * stride];
        let frame = decoded.frame;
        assert_eq!(frame.y, expected[..area]);
        assert_eq!(frame.u, expected[area..area + area / 4]);
        assert_eq!(frame.v, expected[area + area / 4..]);
        count += 1;
        Ok(())
    }).unwrap();
    assert!(count > 2 && timeline.next().is_none());
    assert_eq!(count * stride, movie.frames.len());
    assert_ne!(&movie.frames[..stride], &movie.frames[stride..2 * stride]);
    println!("{label}: {count} Rust-decoded frames matched independent FFmpeg YUV420p");
    let colour = MovieColourPolicy::Bt601Limited420Nearest;
    for ordinal in [1, count-1] {
        let raster = decoder::decode_frame(&mut packets, ordinal as u32, colour).unwrap().unwrap();
        let identity = raster.identity();
        let fields: Vec<_> = movie.oracle[0].lines().nth(ordinal+2).unwrap().split(',').collect();
        let value = |index:usize| fields[index].parse::<u64>().unwrap();
        assert_eq!((identity.ordinal, identity.packet.pts, identity.packet.dts, identity.packet.duration,
            u64::from(identity.packet.size), u64::from(identity.packet.offset), identity.packet.keyframe,
            identity.dimensions, identity.colour),
            (ordinal as u32, value(0), value(1), value(2), value(3), value(4), fields[5].starts_with('K'),
            (movie.width as u16,movie.height as u16), colour));
        let expected = &movie.frames[ordinal * stride..(ordinal+1) * stride];
        let (width, height) = (movie.width as usize, movie.height as usize);
        assert_eq!(raster.rgb8().len(), width*height*3);
        for (index, rgb) in raster.rgb8().chunks_exact(3).enumerate() {
            let chroma = (index/width/2)*(width/2) + index%width/2;
            let luma = (f64::from(expected[index])-16.0)*(255.0/219.0);
            let cb = (f64::from(expected[area+chroma])-128.0)*(255.0/224.0);
            let cr = (f64::from(expected[area+area/4+chroma])-128.0)*(255.0/224.0);
            let kr = 0.299;
            let kb = 0.114;
            let kg = 1.0-kr-kb;
            let red = luma+2.0*(1.0-kr)*cr;
            let blue = luma+2.0*(1.0-kb)*cb;
            let green = (luma-kr*red-kb*blue)/kg;
            let reference = [red,green,blue].map(|v| v.round().clamp(0.0,255.0) as u8);
            assert!(rgb.iter().zip(reference).all(|(a,b)| a.abs_diff(b)<=1),
                "frame {ordinal} pixel {index}: {rgb:?} vs {reference:?}");
        }
        if ordinal == 1 {
            assert!(!identity.packet.keyframe);
            assert!(packets.next(MovieCodec::H264, &mut output).unwrap().unwrap().dts > identity.packet.dts);
        }
    }
    assert!(decoder::decode_frame(&mut packets,count as u32,colour).unwrap().is_none());
    println!("{label}: emitted ordinal 1 and final drained ordinal {} match independent BT.601 RGB (one-level bound); missing ordinal refused",count-1);
    assert!(packets.seek_packet(MovieCodec::PcmS16Le, 0).unwrap());
    assert!(matches!(packets.next_pcm(&mut []), Err(MediaError::ScratchTooSmall)));
    let expected_track = packets.tracks()[1];
    let mut frames = 0usize;
    let mut samples = 0usize;
    let mut positive = false;
    let mut negative = false;
    let mut distinct_channels = false;
    loop {
        output.fill(0xa5);
        let Some(decoded) = packets.next_pcm(&mut output).unwrap() else { break; };
        let packet = decoded.packet();
        assert_eq!(packet.track, expected_track);
        assert_eq!((decoded.channels().get(), decoded.sample_rate()), (movie.channels, movie.rate));
        assert_eq!((packet.dts, packet.pts, packet.duration), (frames as u64, frames as u64, decoded.frames().len() as u64));
        assert_eq!(decoded.samples().len(), decoded.frames().len() * usize::from(movie.channels));
        for frame in decoded.frames() {
            let mut values = frame.samples();
            assert_eq!(values.len(), 2);
            let [left, right] = [values.next().unwrap(), values.next().unwrap()];
            distinct_channels |= left != right;
            for value in [left,right] {
                positive |= value > 0;
                negative |= value < 0;
                let at = samples * 2;
                let expected = i16::from_le_bytes(movie.pcm[at..at+2].try_into().unwrap());
                assert_eq!(value, expected);
                samples += 1;
            }
            frames += 1;
        }
        let first_sample = (frames - packet.duration as usize) * usize::from(movie.channels);
        assert!(decoded.samples().zip(movie.pcm[first_sample * 2..samples * 2].chunks_exact(2))
            .all(|(actual, expected)| actual == i16::from_le_bytes(expected.try_into().unwrap())));
        assert!(output[packet.size as usize..].iter().all(|&byte| byte == 0xa5));
    }
    assert_eq!(samples * 2, movie.pcm.len());
    assert!(positive && negative && distinct_channels);
    println!("{label}: {frames} signed PCM frames, {samples} ordered channel samples matched independent FFmpeg");
    let packet_closed = packets.close().unwrap();
    assert_eq!(packet_closed.status, 0);
    drop(selected);
    assert_eq!(files.stat(closed.handle), Err(FileError::InvalidHandle));
    assert_eq!(files.stat(packet_closed.handle), Err(FileError::InvalidHandle));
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

        let (catalog, files) = worker.file_context();
        let mut movies = MovieBrowse::open(catalog, directory, None).unwrap();
        assert_eq!(movies.current(catalog).unwrap().unwrap().name, bad);
        assert_eq!(movies.step(catalog, Direction::Previous).unwrap().unwrap().name, second.name);
        verify(&movies, catalog, files, &second, "second MOV (mixed case)");
        assert_eq!(movies.step(catalog, Direction::Previous).unwrap().unwrap().name, first.name);
        assert_eq!(movies.step(catalog, Direction::Previous).unwrap(), None);
        verify(&movies, catalog, files, &first, "first MOV (same stem as photos)");
        for excluded in [jpg, raf, name("SKIP.MP4"), name("DIR.MOV")] {
            assert_eq!(movies.select(catalog, &excluded), Err(CatalogError::NotFound));
        }
        assert_eq!(movies.current(catalog).unwrap().unwrap().name, first.name);
        assert_eq!(movies.step(catalog, Direction::Next).unwrap().unwrap().name, second.name);
        assert_eq!(movies.step(catalog, Direction::Next).unwrap().unwrap().name, bad);
        assert_eq!(movies.step(catalog, Direction::Next).unwrap(), None);
        assert!(matches!(movies.inspect_current(catalog, files, &mut [0; 64]),
            Err(BrowseError::Media(MediaError::Truncated))));
        assert_eq!(movies.current(catalog).unwrap().unwrap().name, bad);
        println!("truncated MOV inspection refused, selection unchanged; JPG/RAF/MP4/directory excluded from Movies and MOV excluded from Photos/FRAME erase");
        movies.select(catalog, &first.name).unwrap();
        verify(&movies, catalog, files, &first, "explicit first MOV reselection");
        let empty = MovieBrowse::open(catalog, directory.join(&name("DIR.MOV")).unwrap(), None).unwrap();
        assert_eq!(empty.current(catalog).unwrap(), None);
        assert!(matches!(empty.inspect_current(catalog, files, &mut [0; 64]),
            Err(BrowseError::Catalog(CatalogError::NotFound))));
        let mut corrupt = MovieBrowse::open(catalog, directory.join(&name("BADPACK")).unwrap(), None).unwrap();
        for (filename, error) in [("OFFSET.MOV", MediaError::Malformed), ("EDITS.MOV", MediaError::UnsupportedFormat),
            ("REORDER.MOV", MediaError::UnsupportedFormat)] {
            corrupt.select(catalog, &name(filename)).unwrap();
            let mut selected = corrupt.inspect_current(catalog, files, &mut [0; 64]).unwrap();
            assert!(matches!(selected.open_packets(), Err(BrowseError::Media(actual)) if actual == error));
        }
        corrupt.select(catalog, &name("AVCC.MOV")).unwrap();
        let mut selected = corrupt.inspect_current(catalog, files, &mut [0; 64]).unwrap();
        let mut packets = selected.open_packets().unwrap();
        assert_eq!(decoder::decode(&mut packets, |_| panic!("invalid avcC emitted a frame")), Err(MediaError::UnsupportedFormat));
        let completion = packets.close().unwrap();
        assert_eq!(completion.status, 0);
        drop(selected);
        assert_eq!(files.stat(completion.handle), Err(FileError::InvalidHandle));
        println!("unsupported three-byte AVC sample length refused before frame output; selected packet lease closed");
        println!("invalid sample extent, edit lists and composition offsets refused");
    }
    assert_eq!(image, read_file(&args[0]));
}
