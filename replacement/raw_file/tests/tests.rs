use xm1_raw_file::{black_level, Black, Extent, Header, Refusal, Saved, DIRECTORY_BYTES, HEADER_BYTES, RECORD_BYTES, TAG_BLOCK_BYTES};

const FILE: u32 = 25_892_864;

fn put(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_be_bytes());
}
fn header() -> [u8; HEADER_BYTES] {
    let mut bytes = [0; HEADER_BYTES];
    bytes[..16].copy_from_slice(b"FUJIFILMCCD-RAW ");
    bytes[0x1c..0x20].copy_from_slice(b"X-M1");
    for (at, value) in [(0x54, 148), (0x58, 616_574), (0x5c, 616_912), (0x60, 22_064), (0x64, 638_976), (0x68, 25_253_888)] {
        put(&mut bytes, at, value);
    }
    bytes
}

#[test]
fn the_header_gives_the_parts() {
    let parts = Header::parse(&header(), FILE).unwrap();
    assert_eq!(parts.preview, Extent { offset: 148, bytes: 616_574 });
    assert_eq!(parts.tags, Extent { offset: 616_912, bytes: 22_064 });
    assert_eq!(parts.raw, Extent { offset: 638_976, bytes: 25_253_888 });
}

#[test]
fn a_part_outside_the_file_is_refused() {
    assert_eq!(Header::parse(&header(), FILE - 1), Err(Refusal::Damaged));
    for at in [0x54, 0x5c, 0x64] {
        let mut bytes = header();
        put(&mut bytes, at, u32::MAX - 10);
        assert_eq!(Header::parse(&bytes, FILE), Err(Refusal::Damaged), "{at:#x}");
    }
}

#[test]
fn another_file_and_another_camera_have_their_own_answers() {
    let mut jpeg = header();
    jpeg[..4].copy_from_slice(&[0xff, 0xd8, 0xff, 0xe1]);
    assert_eq!(Header::parse(&jpeg, FILE), Err(Refusal::NotRaf));
    for name in [b"X-E1\0", b"X-M10"] {
        let mut other = header();
        other[0x1c..0x21].copy_from_slice(name);
        assert_eq!(Header::parse(&other, FILE), Err(Refusal::OtherCamera));
    }
}

fn directory() -> [u8; DIRECTORY_BYTES] {
    let mut bytes = [0; DIRECTORY_BYTES];
    bytes[..8].copy_from_slice(b"II\x2a\0\x08\0\0\0");
    let values = [5120, 3288, 12, 4, 1920, 0, 2048, 25_251_840, 142, 224];
    for (index, value) in values.into_iter().enumerate() {
        let entry = 28 + 12 * index;
        bytes[entry..entry + 2].copy_from_slice(&(0xf001 + index as u16).to_le_bytes());
        bytes[entry + 8..entry + 12].copy_from_slice(&u32::to_le_bytes(value));
    }
    for index in 0..36 {
        bytes[224 + 4 * index..][..4].copy_from_slice(&(240 + index as u32).to_le_bytes());
    }
    bytes
}

#[test]
fn the_directory_gives_the_black_level_of_each_place() {
    assert_eq!(black_level(&directory()), Ok(Black(core::array::from_fn(|index| 240 + index as u16))));
}

#[test]
fn pixels_that_lie_otherwise_are_refused() {
    // Width, height, bits, first pixel and length.
    for index in [0, 1, 2, 6, 7] {
        let mut bytes = directory();
        bytes[28 + 12 * index + 8] ^= 1;
        assert_eq!(black_level(&bytes), Err(Refusal::Damaged), "{index}");
    }
}

/// Ten tags, the last with the record.
fn block(edit: impl Fn(&mut [u8])) -> Box<[u8; TAG_BLOCK_BYTES]> {
    let mut bytes = Vec::from(10u32.to_be_bytes());
    for (tag, length) in [(0x100u16, 4u16), (0x110, 4), (0x111, 4), (0x112, 4), (0x113, 4), (0x130, 4), (0x131, 36), (0x141, 4), (0x9650, 4), (0xc000, 21_952)] {
        bytes.extend(tag.to_be_bytes());
        bytes.extend(length.to_be_bytes());
        let start = bytes.len();
        bytes.resize(start + usize::from(length), 0);
        if tag == 0xc000 {
            let value = &mut bytes[start..];
            for (index, byte) in value.iter_mut().enumerate() {
                *byte = (index * 7 + index / 251) as u8;
            }
            value[..4].copy_from_slice(&0x014d_0000u32.to_le_bytes());
            value[4 + 0x2f0 + 0x1298..][..4].copy_from_slice(&0x23a8u32.to_le_bytes());
            edit(value);
        }
    }
    bytes.into_boxed_slice().try_into().unwrap()
}
fn restored(block: &[u8; TAG_BLOCK_BYTES]) -> Result<[u8; RECORD_BYTES], Refusal> {
    let mut record = [0xee; RECORD_BYTES];
    Saved::find(block).map(|saved| saved.restore(&mut record)).map(|()| record)
}

#[test]
fn the_saved_record_comes_back_and_the_rest_stays() {
    let block = block(|_| ());
    let record = restored(&block).unwrap();
    let value = &block[TAG_BLOCK_BYTES - 21_952..];
    // The film simulation, the white balance's gains and the last byte.
    assert_eq!(record[0x508..0x50c], value[4 + 0xe4..][..4]);
    assert_eq!(record[0x71c..0x722], value[4 + 0x2f8..][..6]);
    assert_eq!(record[0x27cf], value[4 + 0x23a3]);
    for hole in [0..0x424, 0x4a8 + 400..0x638, 0x220c..0x2210, 0x2714..0x2718] {
        assert!(record[hole.clone()].iter().all(|&byte| byte == 0xee), "{hole:x?}");
    }
}

#[test]
fn an_older_firmware_of_the_camera_is_read_and_another_layout_is_not() {
    assert!(restored(&block(|value| value[2] = 0x4a)).is_ok());
    assert_eq!(restored(&block(|value| value[3] = 2)).err(), Some(Refusal::OtherVersion));
    assert_eq!(restored(&block(|value| value[4 + 0x2f0 + 0x1298] ^= 4)).err(), Some(Refusal::Damaged));
}

#[test]
fn a_broken_list_of_tags_is_refused() {
    for (at, value) in [(3, 9), (6, 0xff), (TAG_BLOCK_BYTES - 21_952 - 4, 0xc1)] {
        let mut bytes = block(|_| ());
        bytes[at] = value;
        assert_eq!(restored(&bytes).err(), Some(Refusal::Damaged), "{at}");
    }
}
