//! `clip-decodes FFMPEG FFPROBE DIRECTORY`: clips of every format, with the owned header around pictures and sound that
//! ffmpeg made, have to give the same pictures and the same sound back. So has a clip whose power is cut, at every write
//! after its first index.

use std::path::Path;
use std::process::Command;

use xm1_movie::clip::{BusAddress, Clip, Coded, Command as Work, Part, Ring, Taken, SAFE_FROM_CUTS};
use xm1_movie::file::{FileTime, Header, Indexes, ParameterSets, StoredLength, FIRST_DATA_BYTES, HEADER_BYTES, LENGTH_SECTOR, SECTOR};
use xm1_movie::format::{Format, Rate, Size, SOUND_FRAME_BYTES, SOUND_RATE};

const SECONDS: u32 = 2;
/// Main profile without what would make the picture's parameter set longer than the header's four bytes.
const X264: &str = "qp=26:ipratio=1:chroma-qp-offset=0:psy=0:cabac=0:bframes=0:scenecut=0:slices=1:threads=1:sliced-threads=0:weightp=0:ref=1:8x8dct=0";

fn run(program: &str, arguments: &[&str]) -> Vec<u8> {
    let one_thread = ["-threads", "1"];
    let output = Command::new(program).args(one_thread.iter().filter(|_| program.ends_with("ffmpeg"))).args(arguments).output().unwrap_or_else(|error| panic!("{program}: {error}"));
    let complaint = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success() && complaint.is_empty(), "{program} {arguments:?}\n{complaint}");
    output.stdout
}

fn picture_rate(rate: Rate) -> &'static str {
    match rate {
        Rate::Sixty => "60000/1001",
        Rate::Thirty => "30000/1001",
        Rate::TwentyFour => "24/1",
    }
}

/// The units of a byte stream without their start codes.
fn units(stream: &[u8]) -> Vec<&[u8]> {
    const START: [u8; 3] = [0, 0, 1];
    let starts: Vec<usize> = stream.windows(3).enumerate().filter(|(_, bytes)| *bytes == START).map(|(at, _)| at).collect();
    let ends = starts.iter().skip(1).copied().chain([stream.len()]);
    starts.iter().zip(ends).map(|(start, end)| &stream[start + 3..end]).map(|unit| &unit[..unit.iter().rposition(|&byte| byte != 0).map_or(0, |last| last + 1)]).collect()
}

fn clip(format: Format, stream: &[u8], sound: &[u8]) -> Vec<u8> {
    let mut sets = ParameterSets { sequence: [0; 28], picture: [0; 4] };
    let mut bytes = vec![0; HEADER_BYTES];
    let mut header = Header::new((&mut bytes[..]).try_into().unwrap(), format, u32::MAX, Indexes::None);
    let (mut data, mut second) = (Vec::new(), Vec::new());
    let mut sound = sound.chunks(format.rate().sound_bytes() as usize);
    for unit in units(stream) {
        match unit[0] & 0x1f {
            7 => sets.sequence[..unit.len()].copy_from_slice(unit),
            8 => sets.picture[..unit.len()].copy_from_slice(unit),
            1 | 5 => {
                let stored = StoredLength::of(unit.len() as u32 + 4).unwrap();
                let end = second.len() + stored.bytes() as usize;
                second.extend(stored.prefix());
                second.extend(unit);
                second.resize(end, 0);
                if let Some(piece) = header.picture(stored).ok().expect("the file has room") {
                    assert_eq!(piece.at as usize, HEADER_BYTES + data.len());
                    data.extend(sound.next().expect("sound for each second"));
                    data.append(&mut second);
                }
            }
            _ => {}
        }
    }
    let mut file = header.finish(FileTime(0), &sets, &[]).expect("a whole second").to_vec();
    file.append(&mut data);
    file
}

fn check(ffmpeg: &str, ffprobe: &str, directory: &Path, size: Size, rate: Rate) -> bool {
    let Some(format) = Format::new(size, rate) else { return false };
    let name = |suffix: &str| directory.join(format!("{size:?}-{rate:?}.{suffix}")).into_os_string().into_string().unwrap();
    let (stream, sound, file) = (name("h264"), name("raw"), name("MOV"));
    let pictures = SECONDS * rate.pictures();
    let frames = SECONDS * rate.sound_frames();

    let source = format!("testsrc2=size={}x{}:rate={}", size.width(), size.height(), picture_rate(rate));
    let options = format!("{X264}:keyint={0}:min-keyint={0}", rate.pictures());
    let quiet = ["-v", "error", "-xerror", "-y"];
    let make_pictures = ["-f", "lavfi", "-i", &source, "-frames:v", &pictures.to_string(), "-pix_fmt", "yuv420p", "-c:v", "libx264", "-profile:v", "main", "-x264-params", &options, &stream];
    run(ffmpeg, &[&quiet[..], &make_pictures].concat());
    let tones = format!("aevalsrc=sin(2800*t)|sin(4100*t):s={SOUND_RATE}");
    let make_sound = ["-f", "lavfi", "-i", &tones, "-af", &format!("atrim=end_sample={frames}"), "-f", "s16le", &sound];
    run(ffmpeg, &[&quiet[..], &make_sound].concat());

    let source_sound = std::fs::read(&sound).unwrap();
    assert_eq!(source_sound.len(), (frames * SOUND_FRAME_BYTES) as usize);
    std::fs::write(&file, clip(format, &std::fs::read(&stream).unwrap(), &source_sound)).unwrap();

    let probe = |stream: &str, fields: &str| {
        let shown = run(ffprobe, &["-v", "error", "-select_streams", stream, "-show_entries", &format!("stream={fields}"), "-of", "csv=p=0", &file]);
        String::from_utf8(shown).unwrap().trim().to_owned()
    };
    let shown = probe("v:0", "codec_name,width,height,avg_frame_rate,nb_frames");
    assert_eq!(shown, format!("h264,{},{},{},{pictures}", size.width(), size.height(), picture_rate(rate)));
    assert_eq!(probe("a:0", "codec_name,sample_rate,channels,duration_ts"), format!("pcm_s16le,{SOUND_RATE},2,{frames}"));

    let decoded = |file: &str| run(ffmpeg, &["-v", "error", "-xerror", "-i", file, "-map", "0:v", "-fps_mode", "passthrough", "-f", "md5", "-"]);
    assert_eq!(decoded(&file), decoded(&stream), "{format:?}: pictures");
    let heard = run(ffmpeg, &["-v", "error", "-xerror", "-i", &file, "-map", "0:a", "-f", "s16le", "-"]);
    assert!(heard == source_sound, "{format:?}: sound");
    println!("{format:?}: {pictures} pictures and {frames} sound frames equal");
    true
}

/// Records `stream` and `sound` through the clip's own order of work, and gives `cut` the file as a power cut after each
/// write leaves it, and the seconds it has to have.
fn record(format: Format, stream: &[u8], sound: &[u8], mut cut: impl FnMut(&[u8], u32)) {
    const RING: Ring = Ring { at: BusAddress(0x5000_0000), slot_bytes: 0x8_0000 };
    const ENGINE: BusAddress = BusAddress(0x4000_0000);
    let (rate, sound_bytes) = (format.rate(), format.rate().sound_bytes() as usize);
    let mut sets = ParameterSets { sequence: [0; 28], picture: [0; 4] };
    let mut pictures = Vec::new();
    for unit in units(stream) {
        match unit[0] & 0x1f {
            7 => sets.sequence[..unit.len()].copy_from_slice(unit),
            8 => sets.picture[..unit.len()].copy_from_slice(unit),
            1 | 5 => pictures.push([&[0, 0, 0, 1], unit].concat()),
            _ => {}
        }
    }
    let seconds = pictures.len() as u32 / rate.pictures();
    let mut header = vec![0; HEADER_BYTES];
    let mut clip = Clip::<4>::new((&mut header[..]).try_into().unwrap(), format, RING, seconds, u32::MAX, SAFE_FROM_CUTS);
    let mut ring = vec![0u8; 4 * RING.slot_bytes as usize];
    let place = |at: BusAddress| (at.0 - RING.at.0) as usize;
    let (mut file, mut named, mut indexed): (Vec<u8>, usize, u32) = (Vec::new(), 0, 0);
    let (mut asked, mut heard, mut taken, mut index) = (0, 0, 0, vec![0; 0x2_0000]);
    let first: [u8; FIRST_DATA_BYTES] = sound[..FIRST_DATA_BYTES].try_into().unwrap();
    while !clip.is_done() {
        while let Some(work) = clip.next() {
            match work {
                Work::RecordSound { to, .. } => {
                    ring[place(to)..][..sound_bytes].copy_from_slice(&sound[asked * sound_bytes..][..sound_bytes]);
                    asked += 1;
                    continue;
                }
                Work::Store { to, stored, .. } => {
                    let (to, coded) = (&mut ring[place(to)..][..stored.bytes() as usize], &pictures[taken - 1]);
                    to[..4].copy_from_slice(&stored.prefix());
                    to[4..coded.len()].copy_from_slice(&coded[4..]);
                    to[coded.len()..].fill(0);
                    clip.stored();
                    continue;
                }
                Work::StopDevices | Work::Close => continue,
                Work::Drop => panic!("the clip is lost"),
                Work::WriteHeaderSpace => file = clip.beginning().to_vec(),
                Work::Write { from, piece } => file.extend_from_slice(&ring[place(from)..][..piece.bytes() as usize]),
                Work::WriteIndex { seconds } => {
                    file.extend_from_slice(clip.index(seconds, FileTime(0), &sets, &mut index));
                    if named == 0 { indexed = seconds; }
                }
                Work::Commit => named = file.len(),
                Work::WriteLength { seconds } => {
                    clip.length_sector(seconds, &first, (&mut file[LENGTH_SECTOR..][..SECTOR]).try_into().unwrap());
                    indexed = seconds;
                }
                Work::WriteHeader => {
                    let header = clip.header(FileTime(0), &sets, &[]).unwrap();
                    file[SECTOR..LENGTH_SECTOR].copy_from_slice(&header[SECTOR..LENGTH_SECTOR]);
                }
                Work::WriteFirstSector => file[..SECTOR].copy_from_slice(&clip.beginning()[..SECTOR]),
                Work::WriteLastLength => file[LENGTH_SECTOR..HEADER_BYTES].copy_from_slice(&clip.beginning()[LENGTH_SECTOR..]),
            }
            if named > 0 { cut(&file[..named], indexed); }
            clip.written();
        }
        if clip.picture() == Taken::Code {
            clip.coded(Coded { first: Part { at: ENGINE, bytes: pictures[taken].len() as u32 }, second: None });
            taken += 1;
        }
        // A second of sound ends with the second's last picture.
        if taken > 0 && taken % rate.pictures() as usize == 0 && taken / rate.pictures() as usize > heard {
            heard += 1;
            clip.sound_done();
        }
    }
    assert_eq!(indexed, seconds);
}

fn check_cuts(ffmpeg: &str, directory: &Path) {
    const SECONDS: u32 = 23;
    let format = Format::new(Size::Vga, Rate::Thirty).unwrap();
    let name = |suffix: &str| directory.join(format!("cut.{suffix}")).into_os_string().into_string().unwrap();
    let (stream, sound, file) = (name("h264"), name("raw"), name("MOV"));
    let (pictures, frames) = (SECONDS * format.rate().pictures(), SECONDS * format.rate().sound_frames());
    let quiet = ["-v", "error", "-xerror", "-y"];
    let source = format!("testsrc2=size=640x480:rate={}", picture_rate(format.rate()));
    let options = format!("{X264}:keyint=30:min-keyint=30");
    run(ffmpeg, &[&quiet[..], &["-f", "lavfi", "-i", &source, "-frames:v", &pictures.to_string(), "-pix_fmt", "yuv420p", "-c:v", "libx264", "-profile:v", "main", "-x264-params", &options, &stream]].concat());
    let tones = format!("aevalsrc=sin(2800*t)|sin(4100*t):s={SOUND_RATE}");
    run(ffmpeg, &[&quiet[..], &["-f", "lavfi", "-i", &tones, "-af", &format!("atrim=end_sample={frames}"), "-f", "s16le", &sound]].concat());
    let source_sound = std::fs::read(&sound).unwrap();
    let decoded = |file: &str| -> Vec<String> {
        let shown = run(ffmpeg, &["-v", "error", "-xerror", "-i", file, "-map", "0:v", "-fps_mode", "passthrough", "-f", "framemd5", "-"]);
        String::from_utf8(shown).unwrap().lines().filter(|line| !line.starts_with('#')).map(|line| line.rsplit(',').next().unwrap().trim().to_owned()).collect()
    };
    let whole = decoded(&stream);
    let mut lengths = Vec::new();
    record(format, &std::fs::read(&stream).unwrap(), &source_sound, |bytes, seconds| {
        std::fs::write(&file, bytes).unwrap();
        assert!(decoded(&file) == whole[..(seconds * format.rate().pictures()) as usize], "pictures of a cut at {seconds} s");
        let heard = run(ffmpeg, &["-v", "error", "-xerror", "-i", &file, "-map", "0:a", "-f", "s16le", "-"]);
        assert!(heard == source_sound[..(seconds * format.rate().sound_bytes()) as usize], "sound of a cut at {seconds} s");
        lengths.push(seconds);
    });
    println!("cuts after {} writes: files of {lengths:?} seconds", lengths.len());
    lengths.dedup();
    assert_eq!(lengths, [1, 10, 20, SECONDS]);
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [ffmpeg, ffprobe, directory] = &arguments[..] else { panic!("clip-decodes FFMPEG FFPROBE DIRECTORY") };
    let sizes = [Size::Full, Size::Hd, Size::Vga];
    let rates = [Rate::Sixty, Rate::Thirty, Rate::TwentyFour];
    let checked = sizes.iter().flat_map(|&size| rates.map(|rate| (size, rate))).filter(|&(size, rate)| check(ffmpeg, ffprobe, directory.as_ref(), size, rate)).count();
    assert!(checked > 0);
    check_cuts(ffmpeg, directory.as_ref());
}
