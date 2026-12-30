//! `clip-decodes FFMPEG FFPROBE DIRECTORY`: clips of every format, with the owned header around pictures and sound that
//! ffmpeg made, have to give the same pictures and the same sound back.

use std::path::Path;
use std::process::Command;

use xm1_movie::file::{FileTime, Header, ParameterSets, StoredLength, HEADER_BYTES};
use xm1_movie::format::{Format, Rate, Size, SOUND_FRAME_BYTES, SOUND_RATE};

const SECONDS: u32 = 2;
/// Main profile without what would make the picture's parameter set longer than the header's four bytes.
const X264: &str = "qp=26:ipratio=1:chroma-qp-offset=0:psy=0:cabac=0:bframes=0:scenecut=0:slices=1:threads=1:sliced-threads=0:weightp=0:ref=1:8x8dct=0";

fn run(program: &str, arguments: &[&str]) -> Vec<u8> {
    let output = Command::new(program).args(arguments).output().unwrap_or_else(|error| panic!("{program}: {error}"));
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
    let mut header = Header::new((&mut bytes[..]).try_into().unwrap(), format, u32::MAX);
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

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [ffmpeg, ffprobe, directory] = &arguments[..] else { panic!("clip-decodes FFMPEG FFPROBE DIRECTORY") };
    let sizes = [Size::Full, Size::Hd, Size::Vga];
    let rates = [Rate::Sixty, Rate::Thirty, Rate::TwentyFour];
    let checked = sizes.iter().flat_map(|&size| rates.map(|rate| (size, rate))).filter(|&(size, rate)| check(ffmpeg, ffprobe, directory.as_ref(), size, rate)).count();
    assert!(checked > 0);
}
