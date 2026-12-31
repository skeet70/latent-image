use crate::file::{index_bytes, FileTime, Full, Header, Indexes, ParameterSets, Piece, StoredLength, HEADER_BYTES, MOST_SECONDS, MOST_TAG_BYTES};
use crate::format::{Format, Rate, Size};

const SETS: ParameterSets = ParameterSets { sequence: [0x67; 28], picture: [0x68; 4] };

fn buffer() -> Box<[u8; HEADER_BYTES]> {
    vec![0u8; HEADER_BYTES].into_boxed_slice().try_into().unwrap()
}

fn hd() -> Format {
    Format::new(Size::Hd, Rate::Thirty).unwrap()
}

fn length(coded: u32) -> StoredLength {
    StoredLength::of(coded).unwrap()
}

fn add_second(header: &mut Header, coded: u32) -> Result<Option<Piece>, Full> {
    for _ in 0..29 {
        assert_eq!(header.picture(length(coded)), Ok(None));
    }
    header.picture(length(coded))
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn walk(bytes: &[u8], mut at: usize, end: usize) {
    while at < end {
        let size = word(bytes, at) as usize;
        assert!(size >= 8 && at + size <= end, "atom at {at:#x}");
        if matches!(&bytes[at + 4..at + 8], b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" | b"udta" | b"edts" | b"dinf") {
            walk(bytes, at + 8, at + size);
        }
        at += size;
    }
    assert_eq!(at, end);
}

#[test]
fn atoms_nest() {
    for (seconds, tags) in [(1, 0), (3, MOST_TAG_BYTES), (MOST_SECONDS, 7)] {
        let mut bytes = buffer();
        let mut header = Header::new(&mut bytes, hd(), u32::MAX, Indexes::None);
        for _ in 0..seconds {
            add_second(&mut header, 100).unwrap();
        }
        let file = header.finish(FileTime(1), &SETS, &vec![1; tags]).unwrap();
        walk(file, 0, HEADER_BYTES - 8);
        assert_eq!(&file[HEADER_BYTES - 4..], b"mdat");
    }
}

#[test]
fn an_index_names_what_the_header_would() {
    for seconds in [1, 2, 10, 11, 1679] {
        let mut bytes = buffer();
        let mut header = Header::new(&mut bytes, hd(), u32::MAX, Indexes::None);
        for second in 0..seconds {
            add_second(&mut header, 100 + second % 7 * 64).unwrap();
        }
        let mut to = vec![0xa5; index_bytes(hd(), seconds) as usize + 64];
        let index = header.index(seconds, FileTime(1), &SETS, &mut to).to_vec();
        walk(&index, 0, index.len());
        let front = header.finish(FileTime(1), &SETS, &[]).unwrap();
        // Every box of the header but its filler and the camera's own data, which are not in the index.
        let boxes = |file: &[u8]| -> Vec<Vec<u8>> {
            let tags: [&[u8; 4]; 7] = [b"mvhd", b"tkhd", b"stsd", b"stts", b"stsz", b"stco", b"stss"];
            let places = (4..file.len() - 4).filter(|&at| tags.iter().any(|tag| file[at..at + 4] == **tag));
            places.map(|at| file[at - 4..][..word(file, at - 4) as usize].to_vec()).collect()
        };
        assert!(boxes(&index) == boxes(front), "{seconds}");
    }
}

#[test]
fn pieces_follow_each_other() {
    let mut bytes = buffer();
    let mut header = Header::new(&mut bytes, hd(), u32::MAX, Indexes::None);
    let first = add_second(&mut header, 65).unwrap().unwrap();
    assert_eq!(first, Piece { at: HEADER_BYTES as u32, sound: 192_192, pictures: 30 * 128 });
    assert_eq!(add_second(&mut header, 64).unwrap().unwrap().at, first.end());
}

#[test]
fn stored_length_has_room_for_its_prefix() {
    assert_eq!(StoredLength::of(4), None);
    assert_eq!(StoredLength::of(u32::MAX), None);
    assert_eq!(length(65).prefix(), 124u32.to_be_bytes());
}

#[test]
fn a_second_too_many_is_left_out() {
    let mut bytes = buffer();
    let second = 192_192 + 30 * 128;
    let mut header = Header::new(&mut bytes, hd(), HEADER_BYTES as u32 + 2 * second - 1, Indexes::None);
    add_second(&mut header, 100).unwrap();
    assert_eq!(add_second(&mut header, 100), Err(Full));
    let file = header.finish(FileTime(1), &SETS, &[]).unwrap();
    assert_eq!(word(file, HEADER_BYTES - 8), second + 8);

    let mut header = Header::new(&mut bytes, hd(), HEADER_BYTES as u32 + 2 * second, Indexes::None);
    add_second(&mut header, 100).unwrap();
    assert!(add_second(&mut header, 100).unwrap().is_some());
}

#[test]
fn a_shortened_clip_is_one_that_ended_there() {
    let whole = |seconds: u32, kept: u32| {
        let mut bytes = buffer();
        let mut header = Header::new(&mut bytes, hd(), u32::MAX, Indexes::None);
        for second in 0..seconds {
            add_second(&mut header, 100 + 64 * second).unwrap();
        }
        header.picture(length(9000)).unwrap();
        header.keep(kept);
        header.finish(FileTime(1), &SETS, &[]).unwrap().to_vec()
    };
    assert!(whole(5, 2) == whole(2, 2));
}

#[test]
fn no_file_without_a_second() {
    let mut bytes = buffer();
    let mut header = Header::new(&mut bytes, hd(), u32::MAX, Indexes::None);
    header.picture(length(100)).unwrap();
    assert_eq!(header.finish(FileTime(1), &SETS, &[]), None);
}
